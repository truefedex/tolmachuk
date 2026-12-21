// TolmachukAudio: a Core Audio AudioServerPlugIn with two loopback devices.
//
//   "Tolmachuk Mic"      tolmachukd plays the translation into its output side;
//                      a call app picks it as its microphone (input side).
//   "Tolmachuk Speaker"  a call app plays the other side into its output side;
//                      tolmachukd records it from the input side.
//
// Each device is a clock of its own with a ring buffer: what is written to the
// output side at sample time T is read back from the input side at sample time
// T, then cleared, so a stopped writer gives silence rather than a repeating
// echo of the last buffer.
//
// Written from Apple's AudioServerPlugIn.h documentation. It is not derived
// from BlackHole (GPL) or from Apple's sample drivers.

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <mach/mach_time.h>
#include <os/lock.h>
#include <pthread.h>
#include <stdbool.h>
#include <stddef.h>
#include <string.h>

#define EXPORT __attribute__((visibility("default")))

enum {
    kChannels = 2,
    // Ring buffer length and zero time stamp period, in frames (341 ms at 48 kHz).
    kRingFrames = 16384,
    kDeviceCount = 2,
};

static const Float64 kRates[] = { 44100.0, 48000.0 };
enum { kRateCount = sizeof(kRates) / sizeof(kRates[0]) };
static const Float64 kDefaultRate = 48000.0;

static const char* const kManufacturer = "Tolmachuk";

typedef struct {
    const char* name;
    const char* uid;
    AudioObjectID device, inStream, outStream;
    bool canBeDefaultInput, canBeDefaultOutput;
    UInt32 inTerminal, outTerminal;

    // Guarded by gStateMutex.
    Float64 rate;
    bool inActive, outActive;

    // Guarded by ioLock.
    os_unfair_lock ioLock;
    UInt32 ioClients;
    Float64 ticksPerFrame;
    UInt64 anchorHostTime;
    UInt64 periods;

    // Touched only on the device's IO thread (and zeroed when IO starts).
    float ring[kRingFrames * kChannels];
} Device;

static Device gDevices[kDeviceCount] = {
    {
        .name = "Tolmachuk Mic",
        .uid = "TolmachukMic_UID",
        .device = 2, .inStream = 3, .outStream = 4,
        .canBeDefaultInput = false, .canBeDefaultOutput = false,
        .inTerminal = kAudioStreamTerminalTypeMicrophone,
        .outTerminal = kAudioStreamTerminalTypeLine,
    },
    {
        .name = "Tolmachuk Speaker",
        .uid = "TolmachukSpeaker_UID",
        .device = 5, .inStream = 6, .outStream = 7,
        .canBeDefaultInput = false, .canBeDefaultOutput = false,
        .inTerminal = kAudioStreamTerminalTypeLine,
        .outTerminal = kAudioStreamTerminalTypeSpeaker,
    },
};

static pthread_mutex_t gStateMutex = PTHREAD_MUTEX_INITIALIZER;
static AudioServerPlugInHostRef gHost = NULL;
static UInt32 gRefCount = 0;
static Float64 gTicksPerSecond = 0;

// ------------------------------------------------------------------ objects --

static Device* deviceFor(AudioObjectID id) {
    for (int i = 0; i < kDeviceCount; i++)
        if (gDevices[i].device == id) return &gDevices[i];
    return NULL;
}

static Device* deviceOfStream(AudioObjectID id, bool* isInput) {
    for (int i = 0; i < kDeviceCount; i++) {
        if (gDevices[i].inStream == id) { *isInput = true; return &gDevices[i]; }
        if (gDevices[i].outStream == id) { *isInput = false; return &gDevices[i]; }
    }
    return NULL;
}

static bool isSupportedRate(Float64 rate) {
    for (int i = 0; i < kRateCount; i++)
        if (kRates[i] == rate) return true;
    return false;
}

static AudioStreamBasicDescription formatFor(Float64 rate) {
    AudioStreamBasicDescription f;
    memset(&f, 0, sizeof f);
    f.mSampleRate = rate;
    f.mFormatID = kAudioFormatLinearPCM;
    f.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked;
    f.mBytesPerPacket = sizeof(float) * kChannels;
    f.mFramesPerPacket = 1;
    f.mBytesPerFrame = sizeof(float) * kChannels;
    f.mChannelsPerFrame = kChannels;
    f.mBitsPerChannel = 32;
    return f;
}

static bool isSupportedFormat(const AudioStreamBasicDescription* f) {
    AudioStreamBasicDescription want = formatFor(f->mSampleRate);
    return isSupportedRate(f->mSampleRate) && f->mFormatID == want.mFormatID &&
           (f->mFormatFlags & ~kAudioFormatFlagIsNonMixable) == want.mFormatFlags &&
           f->mBytesPerPacket == want.mBytesPerPacket && f->mFramesPerPacket == 1 &&
           f->mBytesPerFrame == want.mBytesPerFrame && f->mChannelsPerFrame == kChannels &&
           f->mBitsPerChannel == 32;
}

static void updateTiming(Device* d) {
    d->ticksPerFrame = gTicksPerSecond / d->rate;
}

// --------------------------------------------------------- property helpers --

// Every Get* below runs in two modes: sizing (out == NULL: report the size in
// *outSize) and fetching (copy at most inSize bytes into out).
typedef struct {
    UInt32 inSize;
    UInt32* outSize;
    void* out;
} Reply;

static OSStatus replyBytes(Reply r, const void* data, UInt32 size) {
    if (r.out) {
        if (r.inSize < size) return kAudioHardwareBadPropertySizeError;
        memcpy(r.out, data, size);
    }
    *r.outSize = size;
    return noErr;
}

#define REPLY(T, value)                                                   \
    do {                                                                  \
        if (r.out) {                                                      \
            if (r.inSize < sizeof(T)) return kAudioHardwareBadPropertySizeError; \
            *(T*)r.out = (value);                                         \
        }                                                                 \
        *r.outSize = sizeof(T);                                           \
        return noErr;                                                     \
    } while (0)

// The caller releases returned strings.
#define REPLY_STRING(cstr) REPLY(CFStringRef, CFStringCreateWithCString(NULL, (cstr), kCFStringEncodingUTF8))

// Variable-length arrays: copy as many items as fit.
static OSStatus replyArray(Reply r, const void* items, UInt32 itemSize, UInt32 count) {
    UInt32 n = count;
    if (r.out) {
        if (r.inSize / itemSize < n) n = r.inSize / itemSize;
        memcpy(r.out, items, (size_t)n * itemSize);
    }
    *r.outSize = n * itemSize;
    return noErr;
}

// kAudioObjectPropertyOwnedObjects may come with a list of classes to keep.
static bool classWanted(AudioClassID cls, UInt32 qualSize, const void* qual) {
    if (qualSize < sizeof(AudioClassID) || qual == NULL) return true;
    const AudioClassID* list = qual;
    for (UInt32 i = 0; i < qualSize / sizeof(AudioClassID); i++)
        if (list[i] == cls || list[i] == kAudioObjectClassID) return true;
    return false;
}

static bool scopeHasInput(AudioObjectPropertyScope s) {
    return s == kAudioObjectPropertyScopeGlobal || s == kAudioObjectPropertyScopeInput;
}
static bool scopeHasOutput(AudioObjectPropertyScope s) {
    return s == kAudioObjectPropertyScopeGlobal || s == kAudioObjectPropertyScopeOutput;
}

// ------------------------------------------------------------------ plug-in --

static OSStatus plugInProperty(const AudioObjectPropertyAddress* a, UInt32 qualSize, const void* qual, Reply r) {
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: REPLY(AudioClassID, kAudioObjectClassID);
    case kAudioObjectPropertyClass: REPLY(AudioClassID, kAudioPlugInClassID);
    case kAudioObjectPropertyOwner: REPLY(AudioObjectID, kAudioObjectUnknown);
    case kAudioObjectPropertyManufacturer: REPLY_STRING(kManufacturer);
    case kAudioPlugInPropertyResourceBundle: REPLY_STRING("");
    case kAudioObjectPropertyOwnedObjects:
    case kAudioPlugInPropertyDeviceList: {
        AudioObjectID ids[kDeviceCount];
        UInt32 n = 0;
        bool filter = a->mSelector == kAudioObjectPropertyOwnedObjects;
        for (int i = 0; i < kDeviceCount; i++)
            if (!filter || classWanted(kAudioDeviceClassID, qualSize, qual)) ids[n++] = gDevices[i].device;
        return replyArray(r, ids, sizeof(AudioObjectID), n);
    }
    case kAudioPlugInPropertyBoxList: return replyArray(r, NULL, sizeof(AudioObjectID), 0);
    case kAudioPlugInPropertyTranslateUIDToBox: REPLY(AudioObjectID, kAudioObjectUnknown);
    case kAudioPlugInPropertyTranslateUIDToDevice: {
        AudioObjectID found = kAudioObjectUnknown;
        if (r.out) {
            if (qualSize < sizeof(CFStringRef) || qual == NULL) return kAudioHardwareBadPropertySizeError;
            CFStringRef want = *(const CFStringRef*)qual;
            for (int i = 0; i < kDeviceCount && want; i++) {
                CFStringRef uid = CFStringCreateWithCString(NULL, gDevices[i].uid, kCFStringEncodingUTF8);
                if (CFStringCompare(uid, want, 0) == kCFCompareEqualTo) found = gDevices[i].device;
                CFRelease(uid);
            }
        }
        REPLY(AudioObjectID, found);
    }
    default: return kAudioHardwareUnknownPropertyError;
    }
}

// ------------------------------------------------------------------- device --

static OSStatus deviceProperty(Device* d, const AudioObjectPropertyAddress* a, UInt32 qualSize, const void* qual,
                               Reply r) {
    AudioObjectPropertyScope scope = a->mScope;
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: REPLY(AudioClassID, kAudioObjectClassID);
    case kAudioObjectPropertyClass: REPLY(AudioClassID, kAudioDeviceClassID);
    case kAudioObjectPropertyOwner: REPLY(AudioObjectID, kAudioObjectPlugInObject);
    case kAudioObjectPropertyName: REPLY_STRING(d->name);
    case kAudioObjectPropertyManufacturer: REPLY_STRING(kManufacturer);
    case kAudioDevicePropertyDeviceUID: REPLY_STRING(d->uid);
    case kAudioDevicePropertyModelUID: REPLY_STRING("TolmachukLoopback_ModelUID");
    case kAudioDevicePropertyConfigurationApplication: REPLY_STRING("com.apple.audio.AudioMIDISetup");
    case kAudioObjectPropertyOwnedObjects:
    case kAudioDevicePropertyStreams: {
        AudioObjectID ids[2];
        UInt32 n = 0;
        bool owned = a->mSelector == kAudioObjectPropertyOwnedObjects;
        if (owned && !classWanted(kAudioStreamClassID, qualSize, qual)) return replyArray(r, ids, sizeof ids[0], 0);
        if (owned || scopeHasInput(scope)) ids[n++] = d->inStream;
        if (owned || scopeHasOutput(scope)) ids[n++] = d->outStream;
        return replyArray(r, ids, sizeof ids[0], n);
    }
    case kAudioObjectPropertyControlList: return replyArray(r, NULL, sizeof(AudioObjectID), 0);
    case kAudioDevicePropertyTransportType: REPLY(UInt32, kAudioDeviceTransportTypeVirtual);
    case kAudioDevicePropertyRelatedDevices: return replyArray(r, &d->device, sizeof(AudioObjectID), 1);
    case kAudioDevicePropertyClockDomain: REPLY(UInt32, 0);
    case kAudioDevicePropertyClockIsStable: REPLY(UInt32, 1);
    case kAudioDevicePropertyDeviceIsAlive: REPLY(UInt32, 1);
    case kAudioDevicePropertyDeviceIsRunning: {
        UInt32 running = 0;
        if (r.out) {
            os_unfair_lock_lock(&d->ioLock);
            running = d->ioClients > 0;
            os_unfair_lock_unlock(&d->ioLock);
        }
        REPLY(UInt32, running);
    }
    case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        REPLY(UInt32, scope == kAudioObjectPropertyScopeInput    ? d->canBeDefaultInput
                      : scope == kAudioObjectPropertyScopeOutput ? d->canBeDefaultOutput
                                                                  : 0);
    case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: REPLY(UInt32, 0);
    case kAudioDevicePropertyLatency: REPLY(UInt32, 0);
    case kAudioDevicePropertySafetyOffset: REPLY(UInt32, 0);
    case kAudioDevicePropertyIsHidden: REPLY(UInt32, 0);
    case kAudioDevicePropertyZeroTimeStampPeriod: REPLY(UInt32, kRingFrames);
    case kAudioDevicePropertyNominalSampleRate: {
        Float64 rate = 0;
        if (r.out) {
            pthread_mutex_lock(&gStateMutex);
            rate = d->rate;
            pthread_mutex_unlock(&gStateMutex);
        }
        REPLY(Float64, rate);
    }
    case kAudioDevicePropertyAvailableNominalSampleRates: {
        AudioValueRange ranges[kRateCount];
        for (int i = 0; i < kRateCount; i++) ranges[i] = (AudioValueRange){ kRates[i], kRates[i] };
        return replyArray(r, ranges, sizeof ranges[0], kRateCount);
    }
    case kAudioDevicePropertyPreferredChannelsForStereo: {
        UInt32 pair[2] = { 1, 2 };
        return replyBytes(r, pair, sizeof pair);
    }
    case kAudioDevicePropertyPreferredChannelLayout: {
        UInt32 size = (UInt32)(offsetof(AudioChannelLayout, mChannelDescriptions) +
                               kChannels * sizeof(AudioChannelDescription));
        if (r.out) {
            if (r.inSize < size) return kAudioHardwareBadPropertySizeError;
            AudioChannelLayout* l = r.out;
            memset(l, 0, size);
            l->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
            l->mNumberChannelDescriptions = kChannels;
            l->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Left;
            l->mChannelDescriptions[1].mChannelLabel = kAudioChannelLabel_Right;
        }
        *r.outSize = size;
        return noErr;
    }
    default: return kAudioHardwareUnknownPropertyError;
    }
}

// ------------------------------------------------------------------- stream --

static OSStatus streamProperty(Device* d, bool isInput, const AudioObjectPropertyAddress* a, Reply r) {
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: REPLY(AudioClassID, kAudioObjectClassID);
    case kAudioObjectPropertyClass: REPLY(AudioClassID, kAudioStreamClassID);
    case kAudioObjectPropertyOwner: REPLY(AudioObjectID, d->device);
    case kAudioObjectPropertyOwnedObjects: return replyArray(r, NULL, sizeof(AudioObjectID), 0);
    case kAudioObjectPropertyName: REPLY_STRING(isInput ? "Input" : "Output");
    case kAudioStreamPropertyIsActive: {
        UInt32 active = 0;
        if (r.out) {
            pthread_mutex_lock(&gStateMutex);
            active = isInput ? d->inActive : d->outActive;
            pthread_mutex_unlock(&gStateMutex);
        }
        REPLY(UInt32, active);
    }
    case kAudioStreamPropertyDirection: REPLY(UInt32, isInput ? 1 : 0);
    case kAudioStreamPropertyTerminalType: REPLY(UInt32, isInput ? d->inTerminal : d->outTerminal);
    case kAudioStreamPropertyStartingChannel: REPLY(UInt32, 1);
    case kAudioStreamPropertyLatency: REPLY(UInt32, 0);
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat: {
        Float64 rate = kDefaultRate;
        if (r.out) {
            pthread_mutex_lock(&gStateMutex);
            rate = d->rate;
            pthread_mutex_unlock(&gStateMutex);
        }
        REPLY(AudioStreamBasicDescription, formatFor(rate));
    }
    case kAudioStreamPropertyAvailableVirtualFormats:
    case kAudioStreamPropertyAvailablePhysicalFormats: {
        AudioStreamRangedDescription f[kRateCount];
        for (int i = 0; i < kRateCount; i++) {
            f[i].mFormat = formatFor(kRates[i]);
            f[i].mSampleRateRange = (AudioValueRange){ kRates[i], kRates[i] };
        }
        return replyArray(r, f, sizeof f[0], kRateCount);
    }
    default: return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus anyProperty(AudioObjectID obj, const AudioObjectPropertyAddress* a, UInt32 qualSize, const void* qual,
                            Reply r) {
    if (a == NULL || r.outSize == NULL) return kAudioHardwareIllegalOperationError;
    if (obj == kAudioObjectPlugInObject) return plugInProperty(a, qualSize, qual, r);
    Device* d = deviceFor(obj);
    if (d) return deviceProperty(d, a, qualSize, qual, r);
    bool isInput;
    d = deviceOfStream(obj, &isInput);
    if (d) return streamProperty(d, isInput, a, r);
    return kAudioHardwareBadObjectError;
}

// ------------------------------------------------------ driver entry points --

static AudioServerPlugInDriverRef driverRef(void);

static HRESULT QueryInterface(void* driver, REFIID uuid, LPVOID* out) {
    if (driver != driverRef() || out == NULL) return kAudioHardwareBadObjectError;
    CFUUIDRef want = CFUUIDCreateFromUUIDBytes(NULL, uuid);
    HRESULT result = E_NOINTERFACE;
    if (CFEqual(want, IUnknownUUID) || CFEqual(want, kAudioServerPlugInDriverInterfaceUUID)) {
        pthread_mutex_lock(&gStateMutex);
        gRefCount++;
        pthread_mutex_unlock(&gStateMutex);
        *out = driverRef();
        result = S_OK;
    }
    CFRelease(want);
    return result;
}

static ULONG AddRef(void* driver) {
    if (driver != driverRef()) return 0;
    pthread_mutex_lock(&gStateMutex);
    ULONG n = ++gRefCount;
    pthread_mutex_unlock(&gStateMutex);
    return n;
}

static ULONG Release(void* driver) {
    if (driver != driverRef()) return 0;
    pthread_mutex_lock(&gStateMutex);
    if (gRefCount > 0) gRefCount--;
    ULONG n = gRefCount;
    pthread_mutex_unlock(&gStateMutex);
    return n;
}

static OSStatus Initialize(AudioServerPlugInDriverRef driver, AudioServerPlugInHostRef host) {
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    gHost = host;
    mach_timebase_info_data_t tb;
    mach_timebase_info(&tb);
    gTicksPerSecond = 1e9 * (Float64)tb.denom / (Float64)tb.numer;
    for (int i = 0; i < kDeviceCount; i++) {
        Device* d = &gDevices[i];
        d->ioLock = OS_UNFAIR_LOCK_INIT;
        d->rate = kDefaultRate;
        d->inActive = d->outActive = true;
        d->ioClients = 0;
        updateTiming(d);
    }
    return noErr;
}

static OSStatus CreateDevice(AudioServerPlugInDriverRef driver, CFDictionaryRef description, const AudioServerPlugInClientInfo* client,
                             AudioObjectID* outDevice) {
    (void)driver; (void)description; (void)client; (void)outDevice;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus DestroyDevice(AudioServerPlugInDriverRef driver, AudioObjectID device) {
    (void)driver; (void)device;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus AddDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                const AudioServerPlugInClientInfo* client) {
    (void)client;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    return deviceFor(device) ? noErr : kAudioHardwareBadObjectError;
}

static OSStatus RemoveDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                   const AudioServerPlugInClientInfo* client) {
    return AddDeviceClient(driver, device, client);
}

// The only configuration change is the sample rate; the action is the new rate.
static OSStatus PerformDeviceConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                                 UInt64 action, void* info) {
    (void)info;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    Device* d = deviceFor(device);
    if (!d) return kAudioHardwareBadObjectError;
    Float64 rate = (Float64)action;
    if (!isSupportedRate(rate)) return kAudioHardwareIllegalOperationError;
    pthread_mutex_lock(&gStateMutex);
    d->rate = rate;
    pthread_mutex_unlock(&gStateMutex);
    os_unfair_lock_lock(&d->ioLock);
    updateTiming(d);
    os_unfair_lock_unlock(&d->ioLock);
    return noErr;
}

static OSStatus AbortDeviceConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                               UInt64 action, void* info) {
    (void)driver; (void)device; (void)action; (void)info;
    return noErr;
}

static Boolean HasProperty(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                           const AudioObjectPropertyAddress* a) {
    (void)pid;
    if (driver != driverRef()) return false;
    UInt32 size = 0;
    return anyProperty(obj, a, 0, NULL, (Reply){ 0, &size, NULL }) == noErr;
}

static OSStatus IsPropertySettable(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                   const AudioObjectPropertyAddress* a, Boolean* outSettable) {
    if (outSettable == NULL) return kAudioHardwareIllegalOperationError;
    if (!HasProperty(driver, obj, pid, a)) return kAudioHardwareUnknownPropertyError;
    bool isInput;
    if (deviceFor(obj))
        *outSettable = a->mSelector == kAudioDevicePropertyNominalSampleRate;
    else if (deviceOfStream(obj, &isInput))
        *outSettable = a->mSelector == kAudioStreamPropertyIsActive ||
                       a->mSelector == kAudioStreamPropertyVirtualFormat ||
                       a->mSelector == kAudioStreamPropertyPhysicalFormat;
    else
        *outSettable = false;
    return noErr;
}

static OSStatus GetPropertyDataSize(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                    const AudioObjectPropertyAddress* a, UInt32 qualSize, const void* qual,
                                    UInt32* outSize) {
    (void)pid;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    return anyProperty(obj, a, qualSize, qual, (Reply){ 0, outSize, NULL });
}

static OSStatus GetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                const AudioObjectPropertyAddress* a, UInt32 qualSize, const void* qual,
                                UInt32 inSize, UInt32* outSize, void* out) {
    (void)pid;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    if (out == NULL) return kAudioHardwareIllegalOperationError;
    return anyProperty(obj, a, qualSize, qual, (Reply){ inSize, outSize, out });
}

static OSStatus requestRate(Device* d, Float64 rate) {
    if (!isSupportedRate(rate)) return kAudioDeviceUnsupportedFormatError;
    pthread_mutex_lock(&gStateMutex);
    bool same = d->rate == rate;
    pthread_mutex_unlock(&gStateMutex);
    if (same || gHost == NULL) return noErr;
    return gHost->RequestDeviceConfigurationChange(gHost, d->device, (UInt64)rate, NULL);
}

static OSStatus SetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID obj, pid_t pid,
                                const AudioObjectPropertyAddress* a, UInt32 qualSize, const void* qual,
                                UInt32 inSize, const void* data) {
    (void)pid; (void)qualSize; (void)qual;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    if (a == NULL || data == NULL) return kAudioHardwareIllegalOperationError;
    Device* d = deviceFor(obj);
    if (d) {
        if (a->mSelector != kAudioDevicePropertyNominalSampleRate) return kAudioHardwareUnknownPropertyError;
        if (inSize < sizeof(Float64)) return kAudioHardwareBadPropertySizeError;
        return requestRate(d, *(const Float64*)data);
    }
    bool isInput;
    d = deviceOfStream(obj, &isInput);
    if (!d) return kAudioHardwareBadObjectError;
    switch (a->mSelector) {
    case kAudioStreamPropertyIsActive: {
        if (inSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
        bool active = *(const UInt32*)data != 0;
        pthread_mutex_lock(&gStateMutex);
        bool changed = (isInput ? d->inActive : d->outActive) != active;
        if (isInput) d->inActive = active; else d->outActive = active;
        pthread_mutex_unlock(&gStateMutex);
        if (changed && gHost) {
            AudioObjectPropertyAddress changedAddr = { kAudioStreamPropertyIsActive, kAudioObjectPropertyScopeGlobal,
                                                       kAudioObjectPropertyElementMain };
            gHost->PropertiesChanged(gHost, obj, 1, &changedAddr);
        }
        return noErr;
    }
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat: {
        if (inSize < sizeof(AudioStreamBasicDescription)) return kAudioHardwareBadPropertySizeError;
        const AudioStreamBasicDescription* f = data;
        if (!isSupportedFormat(f)) return kAudioDeviceUnsupportedFormatError;
        return requestRate(d, f->mSampleRate);
    }
    default: return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus StartIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    (void)client;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    Device* d = deviceFor(device);
    if (!d) return kAudioHardwareBadObjectError;
    os_unfair_lock_lock(&d->ioLock);
    if (d->ioClients == 0) {
        d->anchorHostTime = mach_absolute_time();
        d->periods = 0;
        memset(d->ring, 0, sizeof d->ring);
    }
    d->ioClients++;
    os_unfair_lock_unlock(&d->ioLock);
    return noErr;
}

static OSStatus StopIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    (void)client;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    Device* d = deviceFor(device);
    if (!d) return kAudioHardwareBadObjectError;
    os_unfair_lock_lock(&d->ioLock);
    OSStatus result = noErr;
    if (d->ioClients == 0) result = kAudioHardwareNotRunningError;
    else d->ioClients--;
    os_unfair_lock_unlock(&d->ioLock);
    return result;
}

// The device's clock: one time stamp per ring buffer period, derived from
// the host clock.
static OSStatus GetZeroTimeStamp(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                 Float64* outSampleTime, UInt64* outHostTime, UInt64* outSeed) {
    (void)client;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    Device* d = deviceFor(device);
    if (!d) return kAudioHardwareBadObjectError;
    os_unfair_lock_lock(&d->ioLock);
    Float64 ticksPerPeriod = d->ticksPerFrame * kRingFrames;
    UInt64 now = mach_absolute_time();
    while (d->anchorHostTime + (UInt64)((Float64)(d->periods + 1) * ticksPerPeriod) <= now) d->periods++;
    *outSampleTime = (Float64)(d->periods * kRingFrames);
    *outHostTime = d->anchorHostTime + (UInt64)((Float64)d->periods * ticksPerPeriod);
    *outSeed = 1;
    os_unfair_lock_unlock(&d->ioLock);
    return noErr;
}

static OSStatus WillDoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                  UInt32 op, Boolean* outWillDo, Boolean* outInPlace) {
    (void)client;
    if (driver != driverRef() || !deviceFor(device)) return kAudioHardwareBadObjectError;
    bool will = op == kAudioServerPlugInIOOperationReadInput || op == kAudioServerPlugInIOOperationWriteMix;
    if (outWillDo) *outWillDo = will;
    if (outInPlace) *outInPlace = true;
    return noErr;
}

static OSStatus BeginIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client, UInt32 op,
                                 UInt32 frames, const AudioServerPlugInIOCycleInfo* cycle) {
    (void)client; (void)op; (void)frames; (void)cycle;
    if (driver != driverRef() || !deviceFor(device)) return kAudioHardwareBadObjectError;
    return noErr;
}

// Copies frames between an IO buffer and the ring at a sample time. Reading
// clears what was read.
static void ringTransfer(Device* d, Float64 sampleTime, float* buffer, UInt32 frames, bool write) {
    if (sampleTime < 0) sampleTime = 0;
    UInt64 pos = (UInt64)sampleTime % kRingFrames;
    UInt32 done = 0;
    while (done < frames) {
        UInt32 n = frames - done;
        if (n > kRingFrames - pos) n = (UInt32)(kRingFrames - pos);
        float* ring = &d->ring[pos * kChannels];
        float* buf = &buffer[(size_t)done * kChannels];
        size_t bytes = (size_t)n * kChannels * sizeof(float);
        if (write) {
            memcpy(ring, buf, bytes);
        } else {
            memcpy(buf, ring, bytes);
            memset(ring, 0, bytes);
        }
        done += n;
        pos = 0;
    }
}

static OSStatus DoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, AudioObjectID stream,
                              UInt32 client, UInt32 op, UInt32 frames, const AudioServerPlugInIOCycleInfo* cycle,
                              void* mainBuffer, void* secondaryBuffer) {
    (void)client; (void)stream; (void)secondaryBuffer;
    if (driver != driverRef()) return kAudioHardwareBadObjectError;
    Device* d = deviceFor(device);
    if (!d || cycle == NULL) return kAudioHardwareBadObjectError;
    if (mainBuffer == NULL || frames > kRingFrames) return kAudioHardwareIllegalOperationError;
    if (op == kAudioServerPlugInIOOperationWriteMix)
        ringTransfer(d, cycle->mOutputTime.mSampleTime, mainBuffer, frames, true);
    else if (op == kAudioServerPlugInIOOperationReadInput)
        ringTransfer(d, cycle->mInputTime.mSampleTime, mainBuffer, frames, false);
    return noErr;
}

static OSStatus EndIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client, UInt32 op,
                               UInt32 frames, const AudioServerPlugInIOCycleInfo* cycle) {
    return BeginIOOperation(driver, device, client, op, frames, cycle);
}

// ------------------------------------------------------------------ factory --

static AudioServerPlugInDriverInterface gInterface = {
    NULL,
    QueryInterface,
    AddRef,
    Release,
    Initialize,
    CreateDevice,
    DestroyDevice,
    AddDeviceClient,
    RemoveDeviceClient,
    PerformDeviceConfigurationChange,
    AbortDeviceConfigurationChange,
    HasProperty,
    IsPropertySettable,
    GetPropertyDataSize,
    GetPropertyData,
    SetPropertyData,
    StartIO,
    StopIO,
    GetZeroTimeStamp,
    WillDoIOOperation,
    BeginIOOperation,
    DoIOOperation,
    EndIOOperation,
};
static AudioServerPlugInDriverInterface* gInterfacePtr = &gInterface;

static AudioServerPlugInDriverRef driverRef(void) {
    return &gInterfacePtr;
}

// Named in Info.plist (CFPlugInFactories).
EXPORT void* TolmachukAudio_Create(CFAllocatorRef allocator, CFUUIDRef requestedType) {
    (void)allocator;
    if (!CFEqual(requestedType, kAudioServerPlugInTypeUUID)) return NULL;
    AddRef(driverRef());
    return driverRef();
}

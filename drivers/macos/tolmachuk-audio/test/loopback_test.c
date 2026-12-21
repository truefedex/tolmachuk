// Loads TolmachukAudio.driver through CFPlugIn, as coreaudiod does, plays the
// part of the host and checks the properties and the loopback, without
// installing anything.
//
//   drivers/macos/tolmachuk-audio/build.sh --test

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures = 0;
#define CHECK(cond)                                                              \
    do {                                                                         \
        if (!(cond)) { fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); failures++; } \
    } while (0)

static AudioServerPlugInDriverRef drv;
#define D (*drv)

// ---------------------------------------------------------------- fake host --

static UInt32 changeRequests = 0;

static OSStatus hostPropertiesChanged(AudioServerPlugInHostRef h, AudioObjectID o, UInt32 n,
                                      const AudioObjectPropertyAddress* a) {
    (void)h; (void)o; (void)n; (void)a;
    return noErr;
}
static OSStatus hostCopyFromStorage(AudioServerPlugInHostRef h, CFStringRef k, CFPropertyListRef* out) {
    (void)h; (void)k;
    *out = NULL;
    return noErr;
}
static OSStatus hostWriteToStorage(AudioServerPlugInHostRef h, CFStringRef k, CFPropertyListRef v) {
    (void)h; (void)k; (void)v;
    return noErr;
}
static OSStatus hostDeleteFromStorage(AudioServerPlugInHostRef h, CFStringRef k) {
    (void)h; (void)k;
    return noErr;
}
// The real host calls back later on another thread; at once is fine here.
static OSStatus hostRequestChange(AudioServerPlugInHostRef h, AudioObjectID dev, UInt64 action, void* info) {
    (void)h;
    changeRequests++;
    return D->PerformDeviceConfigurationChange(drv, dev, action, info);
}

static AudioServerPlugInHostInterface hostInterface = {
    hostPropertiesChanged, hostCopyFromStorage, hostWriteToStorage, hostDeleteFromStorage, hostRequestChange,
};

// ------------------------------------------------------------------ helpers --

static AudioObjectPropertyAddress addr(AudioObjectPropertySelector sel, AudioObjectPropertyScope scope) {
    AudioObjectPropertyAddress a = { sel, scope, kAudioObjectPropertyElementMain };
    return a;
}

static OSStatus get(AudioObjectID obj, AudioObjectPropertySelector sel, AudioObjectPropertyScope scope,
                    UInt32 qualSize, const void* qual, UInt32 size, void* out, UInt32* outSize) {
    AudioObjectPropertyAddress a = addr(sel, scope);
    UInt32 dummy;
    return D->GetPropertyData(drv, obj, 0, &a, qualSize, qual, size, outSize ? outSize : &dummy, out);
}

static UInt32 getU32(AudioObjectID obj, AudioObjectPropertySelector sel, AudioObjectPropertyScope scope) {
    UInt32 v = 0xDEADBEEF;
    CHECK(get(obj, sel, scope, 0, NULL, sizeof v, &v, NULL) == noErr);
    return v;
}

static Float64 getRate(AudioObjectID dev) {
    Float64 v = 0;
    CHECK(get(dev, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, 0, NULL, sizeof v, &v,
              NULL) == noErr);
    return v;
}

static void getString(AudioObjectID obj, AudioObjectPropertySelector sel, char* buf, size_t len) {
    CFStringRef s = NULL;
    buf[0] = 0;
    CHECK(get(obj, sel, kAudioObjectPropertyScopeGlobal, 0, NULL, sizeof s, &s, NULL) == noErr);
    if (s) {
        CFStringGetCString(s, buf, (CFIndex)len, kCFStringEncodingUTF8);
        CFRelease(s);
    }
}

// Sizes from GetPropertyDataSize must match what GetPropertyData returns.
static void checkSizes(AudioObjectID obj, const AudioObjectPropertySelector* sels, int n,
                       AudioObjectPropertyScope scope) {
    for (int i = 0; i < n; i++) {
        AudioObjectPropertyAddress a = addr(sels[i], scope);
        if (!D->HasProperty(drv, obj, 0, &a)) {
            fprintf(stderr, "FAIL object %u lacks property '%c%c%c%c'\n", obj, (char)(sels[i] >> 24),
                    (char)(sels[i] >> 16), (char)(sels[i] >> 8), (char)sels[i]);
            failures++;
            continue;
        }
        UInt32 size = 0, got = 0;
        CHECK(D->GetPropertyDataSize(drv, obj, 0, &a, 0, NULL, &size) == noErr);
        unsigned char buf[1024];
        CHECK(size <= sizeof buf);
        CHECK(D->GetPropertyData(drv, obj, 0, &a, 0, NULL, sizeof buf, &got, buf) == noErr);
        CHECK(got == size);
        // Release strings we were handed.
        if (size == sizeof(CFStringRef)) {
            CFTypeRef t = *(CFTypeRef*)buf;
            if ((sels[i] == kAudioObjectPropertyName || sels[i] == kAudioObjectPropertyManufacturer ||
                 sels[i] == kAudioDevicePropertyDeviceUID || sels[i] == kAudioDevicePropertyModelUID ||
                 sels[i] == kAudioDevicePropertyConfigurationApplication ||
                 sels[i] == kAudioPlugInPropertyResourceBundle) && t)
                CFRelease(t);
        }
    }
}

static AudioServerPlugInIOCycleInfo cycleAt(Float64 inputTime, Float64 outputTime, UInt32 frames) {
    AudioServerPlugInIOCycleInfo c;
    memset(&c, 0, sizeof c);
    c.mNominalIOBufferFrameSize = frames;
    c.mInputTime.mSampleTime = inputTime;
    c.mOutputTime.mSampleTime = outputTime;
    c.mInputTime.mFlags = c.mOutputTime.mFlags = kAudioTimeStampSampleTimeValid;
    return c;
}

static void writeMix(AudioObjectID dev, AudioObjectID stream, Float64 t, float* buf, UInt32 frames) {
    AudioServerPlugInIOCycleInfo c = cycleAt(0, t, frames);
    CHECK(D->DoIOOperation(drv, dev, stream, 1, kAudioServerPlugInIOOperationWriteMix, frames, &c, buf, NULL) == noErr);
}

static void readInput(AudioObjectID dev, AudioObjectID stream, Float64 t, float* buf, UInt32 frames) {
    AudioServerPlugInIOCycleInfo c = cycleAt(t, 0, frames);
    CHECK(D->DoIOOperation(drv, dev, stream, 1, kAudioServerPlugInIOOperationReadInput, frames, &c, buf, NULL) == noErr);
}

static float maxAbs(const float* b, size_t n) {
    float m = 0;
    for (size_t i = 0; i < n; i++) m = fmaxf(m, fabsf(b[i]));
    return m;
}

// --------------------------------------------------------------------- main --

int main(int argc, char** argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: %s path/to/TolmachukAudio.driver\n", argv[0]);
        return 2;
    }
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8*)argv[1], (CFIndex)strlen(argv[1]), true);
    CFPlugInRef plugin = CFPlugInCreate(NULL, url);
    if (!plugin) { fprintf(stderr, "FAIL cannot open %s\n", argv[1]); return 1; }
    CFArrayRef factories = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    CHECK(factories && CFArrayGetCount(factories) == 1);
    if (!factories || CFArrayGetCount(factories) < 1) return 1;
    IUnknownVTbl** unknown = CFPlugInInstanceCreate(NULL, CFArrayGetValueAtIndex(factories, 0), kAudioServerPlugInTypeUUID);
    CHECK(unknown != NULL);
    if (!unknown) return 1;
    void* iface = NULL;
    CHECK((*unknown)->QueryInterface(unknown, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), &iface) == S_OK);
    drv = iface;
    (*unknown)->Release(unknown);

    CHECK(D->Initialize(drv, &hostInterface) == noErr);

    // Plug-in object.
    const AudioObjectPropertySelector plugInProps[] = {
        kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner,
        kAudioObjectPropertyManufacturer, kAudioObjectPropertyOwnedObjects, kAudioPlugInPropertyDeviceList,
        kAudioPlugInPropertyBoxList, kAudioPlugInPropertyResourceBundle,
    };
    checkSizes(kAudioObjectPlugInObject, plugInProps, sizeof plugInProps / sizeof plugInProps[0],
               kAudioObjectPropertyScopeGlobal);
    AudioObjectID devs[4];
    UInt32 size = 0;
    CHECK(get(kAudioObjectPlugInObject, kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal, 0, NULL,
              sizeof devs, devs, &size) == noErr);
    CHECK(size == 2 * sizeof(AudioObjectID));

    const char* names[2] = { "Tolmachuk Mic", "Tolmachuk Speaker" };
    const char* uids[2] = { "TolmachukMic_UID", "TolmachukSpeaker_UID" };
    for (int i = 0; i < 2; i++) {
        AudioObjectID dev = devs[i];
        char buf[128];
        getString(dev, kAudioObjectPropertyName, buf, sizeof buf);
        CHECK(strcmp(buf, names[i]) == 0);
        getString(dev, kAudioDevicePropertyDeviceUID, buf, sizeof buf);
        CHECK(strcmp(buf, uids[i]) == 0);

        // UID -> device.
        CFStringRef uid = CFStringCreateWithCString(NULL, uids[i], kCFStringEncodingUTF8);
        AudioObjectID found = 0;
        CHECK(get(kAudioObjectPlugInObject, kAudioPlugInPropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal,
                  sizeof uid, &uid, sizeof found, &found, NULL) == noErr);
        CHECK(found == dev);
        CFRelease(uid);

        const AudioObjectPropertySelector devProps[] = {
            kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner,
            kAudioObjectPropertyName, kAudioObjectPropertyManufacturer, kAudioObjectPropertyOwnedObjects,
            kAudioDevicePropertyDeviceUID, kAudioDevicePropertyModelUID, kAudioDevicePropertyTransportType,
            kAudioDevicePropertyRelatedDevices, kAudioDevicePropertyClockDomain, kAudioDevicePropertyDeviceIsAlive,
            kAudioDevicePropertyDeviceIsRunning, kAudioDevicePropertyDeviceCanBeDefaultDevice,
            kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, kAudioDevicePropertyLatency,
            kAudioDevicePropertyStreams, kAudioObjectPropertyControlList, kAudioDevicePropertySafetyOffset,
            kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyAvailableNominalSampleRates,
            kAudioDevicePropertyIsHidden, kAudioDevicePropertyPreferredChannelsForStereo,
            kAudioDevicePropertyPreferredChannelLayout, kAudioDevicePropertyZeroTimeStampPeriod,
            kAudioDevicePropertyConfigurationApplication,
        };
        checkSizes(dev, devProps, sizeof devProps / sizeof devProps[0], kAudioObjectPropertyScopeGlobal);

        AudioObjectID in = 0, out = 0;
        CHECK(get(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput, 0, NULL, sizeof in, &in, &size) ==
              noErr && size == sizeof in);
        CHECK(get(dev, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, 0, NULL, sizeof out, &out, &size) ==
              noErr && size == sizeof out);
        CHECK(in != out && in && out);
        CHECK(getU32(in, kAudioStreamPropertyDirection, kAudioObjectPropertyScopeGlobal) == 1);
        CHECK(getU32(out, kAudioStreamPropertyDirection, kAudioObjectPropertyScopeGlobal) == 0);
        CHECK(getU32(dev, kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, kAudioObjectPropertyScopeOutput) == 0);

        // Owned objects filtered by class.
        AudioClassID streamClass = kAudioStreamClassID, boxClass = kAudioBoxClassID;
        AudioObjectID owned[4];
        CHECK(get(dev, kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal, sizeof streamClass,
                  &streamClass, sizeof owned, owned, &size) == noErr && size == 2 * sizeof(AudioObjectID));
        CHECK(get(dev, kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal, sizeof boxClass, &boxClass,
                  sizeof owned, owned, &size) == noErr && size == 0);

        const AudioObjectPropertySelector streamProps[] = {
            kAudioObjectPropertyBaseClass, kAudioObjectPropertyClass, kAudioObjectPropertyOwner,
            kAudioStreamPropertyIsActive, kAudioStreamPropertyDirection, kAudioStreamPropertyTerminalType,
            kAudioStreamPropertyStartingChannel, kAudioStreamPropertyLatency, kAudioStreamPropertyVirtualFormat,
            kAudioStreamPropertyPhysicalFormat, kAudioStreamPropertyAvailableVirtualFormats,
            kAudioStreamPropertyAvailablePhysicalFormats,
        };
        checkSizes(in, streamProps, sizeof streamProps / sizeof streamProps[0], kAudioObjectPropertyScopeGlobal);
        checkSizes(out, streamProps, sizeof streamProps / sizeof streamProps[0], kAudioObjectPropertyScopeGlobal);

        AudioStreamBasicDescription f;
        CHECK(get(out, kAudioStreamPropertyVirtualFormat, kAudioObjectPropertyScopeGlobal, 0, NULL, sizeof f, &f,
                  NULL) == noErr);
        CHECK(f.mSampleRate == 48000 && f.mChannelsPerFrame == 2 && f.mBitsPerChannel == 32);

        // A property that does not exist.
        AudioObjectPropertyAddress bogus = addr('zzzz', kAudioObjectPropertyScopeGlobal);
        CHECK(!D->HasProperty(drv, dev, 0, &bogus));
    }
    AudioObjectID mic = devs[0], speaker = devs[1];
    AudioObjectID micIn = 0, micOut = 0, spkIn = 0;
    get(mic, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput, 0, NULL, sizeof micIn, &micIn, NULL);
    get(mic, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, 0, NULL, sizeof micOut, &micOut, NULL);
    get(speaker, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput, 0, NULL, sizeof spkIn, &spkIn, NULL);

    // Loopback.
    Boolean willDo = false, inPlace = false;
    CHECK(D->WillDoIOOperation(drv, mic, 1, kAudioServerPlugInIOOperationWriteMix, &willDo, &inPlace) == noErr && willDo);
    CHECK(D->WillDoIOOperation(drv, mic, 1, kAudioServerPlugInIOOperationReadInput, &willDo, &inPlace) == noErr && willDo);
    CHECK(D->WillDoIOOperation(drv, mic, 1, kAudioServerPlugInIOOperationMixOutput, &willDo, &inPlace) == noErr && !willDo);
    CHECK(D->StartIO(drv, mic, 1) == noErr);
    CHECK(D->StartIO(drv, speaker, 1) == noErr);
    CHECK(getU32(mic, kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyScopeGlobal) == 1);

    enum { N = 512 };
    float out[N * 2], in[N * 2];
    const Float64 times[] = { 1000, 16384.0 * 3 - 100 /* wraps around the ring */ };
    for (int k = 0; k < 2; k++) {
        for (int i = 0; i < N * 2; i++) out[i] = sinf((float)i * 0.01f) * 0.5f + 0.001f;
        writeMix(mic, micOut, times[k], out, N);
        memset(in, 0, sizeof in);
        readInput(mic, micIn, times[k], in, N);
        CHECK(memcmp(in, out, sizeof in) == 0);
        readInput(mic, micIn, times[k], in, N); // read once: then silence
        CHECK(maxAbs(in, N * 2) == 0);
    }
    // Devices are independent.
    writeMix(mic, micOut, 5000, out, N);
    readInput(speaker, spkIn, 5000, in, N);
    CHECK(maxAbs(in, N * 2) == 0);

    // Clock: the zero time stamp starts at 0 and stays on period boundaries.
    Float64 st = -1;
    UInt64 ht = 0, seed = 0;
    CHECK(D->GetZeroTimeStamp(drv, mic, 1, &st, &ht, &seed) == noErr);
    CHECK(fmod(st, 16384.0) == 0 && seed == 1 && ht > 0);

    // Sample rate change goes through the host.
    Float64 r44 = 44100;
    AudioObjectPropertyAddress rateAddr = addr(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal);
    Boolean settable = false;
    CHECK(D->IsPropertySettable(drv, mic, 0, &rateAddr, &settable) == noErr && settable);
    CHECK(D->SetPropertyData(drv, mic, 0, &rateAddr, 0, NULL, sizeof r44, &r44) == noErr);
    CHECK(changeRequests == 1 && getRate(mic) == 44100 && getRate(speaker) == 48000);
    Float64 r22 = 22050;
    CHECK(D->SetPropertyData(drv, mic, 0, &rateAddr, 0, NULL, sizeof r22, &r22) == kAudioDeviceUnsupportedFormatError);
    AudioStreamBasicDescription f;
    get(micIn, kAudioStreamPropertyVirtualFormat, kAudioObjectPropertyScopeGlobal, 0, NULL, sizeof f, &f, NULL);
    CHECK(f.mSampleRate == 44100);
    f.mSampleRate = 48000;
    AudioObjectPropertyAddress fmtAddr = addr(kAudioStreamPropertyVirtualFormat, kAudioObjectPropertyScopeGlobal);
    CHECK(D->SetPropertyData(drv, micIn, 0, &fmtAddr, 0, NULL, sizeof f, &f) == noErr);
    CHECK(getRate(mic) == 48000);
    f.mChannelsPerFrame = 1;
    CHECK(D->SetPropertyData(drv, micIn, 0, &fmtAddr, 0, NULL, sizeof f, &f) == kAudioDeviceUnsupportedFormatError);

    CHECK(D->StopIO(drv, mic, 1) == noErr);
    CHECK(D->StopIO(drv, speaker, 1) == noErr);
    CHECK(D->StopIO(drv, mic, 1) == kAudioHardwareNotRunningError);
    CHECK(getU32(mic, kAudioDevicePropertyDeviceIsRunning, kAudioObjectPropertyScopeGlobal) == 0);

    D->Release(drv);
    CFRelease(factories);
    CFRelease(plugin);
    CFRelease(url);
    if (failures) {
        fprintf(stderr, "%d check(s) failed\n", failures);
        return 1;
    }
    printf("loopback_test: all checks passed\n");
    return 0;
}

/*
    Tolmachuk control interface of TolmachukVAD.sys, shared by the driver and
    user mode (crates/tolmachuk-audio/src/windows_vmic.rs mirrors these values:
    change both together and bump TOLMACHUK_IOCTL_VERSION).

    User mode opens \\.\TolmachukVAD (GENERIC_READ | GENERIC_WRITE) and feeds the
    virtual microphone with IOCTL_TOLMACHUK_WRITE_PCM.

    Audio format on this interface: signed 16-bit little-endian, mono,
    TOLMACHUK_RING_SAMPLE_RATE Hz. The driver duplicates it to every channel of the
    capture stream.
*/
#ifndef _TOLMACHUK_IOCTL_H_
#define _TOLMACHUK_IOCTL_H_

#define TOLMACHUK_IOCTL_VERSION       1

#define TOLMACHUK_CTL_DEVICE_NAME     L"\\Device\\TolmachukVAD"
#define TOLMACHUK_CTL_SYMLINK_NAME    L"\\DosDevices\\TolmachukVAD"
#define TOLMACHUK_CTL_USER_PATH       L"\\\\.\\TolmachukVAD"

#define TOLMACHUK_RING_SAMPLE_RATE    48000
// Ring capacity: 1 second.
#define TOLMACHUK_RING_CAPACITY       TOLMACHUK_RING_SAMPLE_RATE

// Vendor device type (0x8000+), distinct from PortCls' FILE_DEVICE_KS so the
// shared dispatch routine can tell the control device apart.
#define FILE_DEVICE_TOLMACHUK         0x8A01

// In: int16 samples. Out: ULONG = number of samples accepted (the rest did
// not fit; retry later). While no app records from the microphone every
// sample is accepted and discarded, so latency never piles up.
#define IOCTL_TOLMACHUK_WRITE_PCM \
    CTL_CODE(FILE_DEVICE_TOLMACHUK, 0x900, METHOD_BUFFERED, FILE_WRITE_DATA)   // 0x8A01A400

// Out: TOLMACHUK_STATUS.
#define IOCTL_TOLMACHUK_GET_STATUS \
    CTL_CODE(FILE_DEVICE_TOLMACHUK, 0x901, METHOD_BUFFERED, FILE_READ_DATA)    // 0x8A016404

// Drops everything buffered (e.g. on barge-in).
#define IOCTL_TOLMACHUK_RESET \
    CTL_CODE(FILE_DEVICE_TOLMACHUK, 0x902, METHOD_BUFFERED, FILE_WRITE_DATA)   // 0x8A01A408

typedef struct _TOLMACHUK_STATUS
{
    ULONG Version;          // TOLMACHUK_IOCTL_VERSION
    ULONG SampleRate;       // TOLMACHUK_RING_SAMPLE_RATE
    ULONG CapacitySamples;  // ring size
    ULONG FillSamples;      // buffered, not yet read by the capture stream
    ULONG CaptureActive;    // 1 while some app records from the microphone
    ULONG Underruns;        // times the capture stream ran dry after having data
    ULONG Overruns;         // writes that did not fit completely
} TOLMACHUK_STATUS, *PTOLMACHUK_STATUS;

#endif // _TOLMACHUK_IOCTL_H_

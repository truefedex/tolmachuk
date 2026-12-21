/*
    Kernel side of the Tolmachuk control device: a ring buffer that user mode
    fills through IOCTLs (see tolmachuk_ioctl.h) and the virtual microphone's
    capture stream drains.
*/
#ifndef _TOLMACHUKCTL_H_
#define _TOLMACHUKCTL_H_

// DriverEntry, after PcInitializeAdapterDriver: route CREATE/CLOSE/CLEANUP/
// DEVICE_CONTROL for the control device to us, everything else to PortCls.
VOID TolmachukCtl_HookDispatch(_In_ PDRIVER_OBJECT DriverObject);

// AddDevice / IRP_MN_REMOVE_DEVICE. (DriverUnload only runs once no device
// object is left, so it has nothing to delete.)
_IRQL_requires_(PASSIVE_LEVEL)
NTSTATUS TolmachukCtl_CreateDevice(_In_ PDRIVER_OBJECT DriverObject);
_IRQL_requires_(PASSIVE_LEVEL)
VOID TolmachukCtl_DeleteDevice();

// Capture stream: RUN entered / left. Entering clears the ring.
_IRQL_requires_max_(DISPATCH_LEVEL)
VOID TolmachukCtl_SetCaptureActive(_In_ BOOLEAN Active);

// Capture stream: fill Bytes of the DMA buffer (integer PCM, 16 or 32 bits)
// from the ring; silence where the ring is empty. Bytes need not be a whole
// number of frames: a partial frame is continued on the next call.
_IRQL_requires_max_(DISPATCH_LEVEL)
VOID TolmachukCtl_FillCapture(
    _Out_writes_bytes_(Bytes) PUCHAR Dst,
    _In_ ULONG Bytes,
    _In_ ULONG BlockAlign,
    _In_ ULONG Channels,
    _In_ ULONG BitsPerSample);

#endif // _TOLMACHUKCTL_H_

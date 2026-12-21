/*
    Tolmachuk control device: lets tolmachukd feed the virtual microphone.

    \Device\TolmachukVAD (user mode: \\.\TolmachukVAD) is a plain, non-PnP device
    object owned by this driver next to the PortCls FDO. Both share the
    driver's dispatch table, so TolmachukCtl_Dispatch picks IRPs for the
    control device by its device type and passes every other IRP to the
    routine PortCls installed.

    The ring (int16 mono @ 48 kHz, 1 s) is written by IOCTL_TOLMACHUK_WRITE_PCM at
    PASSIVE_LEVEL and drained by the capture stream at DISPATCH_LEVEL, under one
    spin lock.
*/
#include <ntddk.h>
#include <wdmsec.h>
#include "tolmachuk_ioctl.h"
#include "tolmachukctl.h"

#define TOLMACHUKCTL_POOLTAG  'cmlT'

// {D3C29D7F-D54E-4DB2-B0A6-2A2D2B8997B0}
static const GUID TolmachukCtlClassGuid =
    { 0xd3c29d7f, 0xd54e, 0x4db2, { 0xb0, 0xa6, 0x2a, 0x2d, 0x2b, 0x89, 0x97, 0xb0 } };

static PDEVICE_OBJECT   g_CtlDevice = NULL;
static PDRIVER_DISPATCH g_PcDispatch[IRP_MJ_MAXIMUM_FUNCTION + 1];

static KSPIN_LOCK       g_RingLock;
static PSHORT           g_Ring = NULL;      // TOLMACHUK_RING_CAPACITY samples
static ULONG            g_Read = 0;         // index of the oldest sample
static ULONG            g_Fill = 0;         // samples buffered
static BOOLEAN          g_CaptureActive = FALSE;
static BOOLEAN          g_Starved = TRUE;
static ULONG            g_Underruns = 0;
static ULONG            g_Overruns = 0;

// The capture stream may ask for a byte count that ends mid-frame; the frame
// being emitted is kept here so the next call continues it.
#define TOLMACHUK_MAX_BLOCK_ALIGN 64
static UCHAR            g_Frame[TOLMACHUK_MAX_BLOCK_ALIGN];
static ULONG            g_FrameOffset = 0;  // 0 = no partial frame pending

extern "C" _Dispatch_type_(IRP_MJ_CREATE) _Dispatch_type_(IRP_MJ_CLOSE)
    _Dispatch_type_(IRP_MJ_CLEANUP) _Dispatch_type_(IRP_MJ_DEVICE_CONTROL)
    DRIVER_DISPATCH TolmachukCtl_Dispatch;

//=============================================================================
// Ring
//=============================================================================
#pragma code_seg()
static ULONG RingWrite(_In_reads_(Count) const SHORT* Src, _In_ ULONG Count)
{
    KIRQL irql;
    ULONG taken;

    KeAcquireSpinLock(&g_RingLock, &irql);
    if (g_Ring == NULL || !g_CaptureActive)
    {
        // Nobody records: behave like a live mic and drop the audio.
        taken = Count;
    }
    else
    {
        ULONG space = TOLMACHUK_RING_CAPACITY - g_Fill;
        ULONG write = (g_Read + g_Fill) % TOLMACHUK_RING_CAPACITY;
        taken = min(Count, space);
        for (ULONG i = 0; i < taken; i++)
        {
            g_Ring[(write + i) % TOLMACHUK_RING_CAPACITY] = Src[i];
        }
        g_Fill += taken;
        if (taken < Count)
        {
            g_Overruns++;
        }
    }
    KeReleaseSpinLock(&g_RingLock, irql);
    return taken;
}

#pragma code_seg()
static VOID RingReset()
{
    KIRQL irql;
    KeAcquireSpinLock(&g_RingLock, &irql);
    g_Read = 0;
    g_Fill = 0;
    g_Starved = TRUE;
    g_FrameOffset = 0;
    KeReleaseSpinLock(&g_RingLock, irql);
}

// Attach/detach take the spin lock, so they must not live in paged code.
#pragma code_seg()
_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID RingAttach(_In_ PSHORT Ring)
{
    KIRQL irql;
    KeAcquireSpinLock(&g_RingLock, &irql);
    g_Ring = Ring;
    g_Read = 0;
    g_Fill = 0;
    g_Starved = TRUE;
    KeReleaseSpinLock(&g_RingLock, irql);
}

#pragma code_seg()
_IRQL_requires_max_(DISPATCH_LEVEL)
static PSHORT RingDetach()
{
    KIRQL irql;
    KeAcquireSpinLock(&g_RingLock, &irql);
    PSHORT ring = g_Ring;
    g_Ring = NULL;
    g_Fill = 0;
    KeReleaseSpinLock(&g_RingLock, irql);
    return ring;
}

#pragma code_seg()
_Use_decl_annotations_
VOID TolmachukCtl_SetCaptureActive(BOOLEAN Active)
{
    KIRQL irql;
    KeAcquireSpinLock(&g_RingLock, &irql);
    g_CaptureActive = Active;
    g_Read = 0;
    g_Fill = 0;
    g_Starved = TRUE;
    g_FrameOffset = 0;
    KeReleaseSpinLock(&g_RingLock, irql);
}

#pragma code_seg()
_Use_decl_annotations_
VOID TolmachukCtl_FillCapture(
    PUCHAR Dst,
    ULONG Bytes,
    ULONG BlockAlign,
    ULONG Channels,
    ULONG BitsPerSample)
{
    if (BlockAlign == 0 || BlockAlign > TOLMACHUK_MAX_BLOCK_ALIGN || Channels == 0 ||
        (BitsPerSample != 16 && BitsPerSample != 32) || BlockAlign < Channels * (BitsPerSample / 8))
    {
        RtlZeroMemory(Dst, Bytes);
        return;
    }

    KIRQL irql;
    KeAcquireSpinLock(&g_RingLock, &irql);
    if (g_FrameOffset >= BlockAlign)
    {
        g_FrameOffset = 0;  // format changed under us; start a fresh frame
    }
    for (ULONG i = 0; i < Bytes; i++)
    {
        if (g_FrameOffset == 0)
        {
            // Build the next frame: one ring sample duplicated to every channel.
            SHORT s = 0;
            if (g_Ring != NULL && g_Fill > 0)
            {
                s = g_Ring[g_Read];
                g_Read = (g_Read + 1) % TOLMACHUK_RING_CAPACITY;
                g_Fill--;
                g_Starved = FALSE;
            }
            else
            {
                if (!g_Starved)
                {
                    g_Underruns++;
                }
                g_Starved = TRUE;
            }
            RtlZeroMemory(g_Frame, BlockAlign);
            for (ULONG c = 0; c < Channels; c++)
            {
                if (BitsPerSample == 16)
                {
                    reinterpret_cast<SHORT*>(g_Frame)[c] = s;
                }
                else
                {
                    reinterpret_cast<LONG*>(g_Frame)[c] = static_cast<LONG>(s) * 65536;
                }
            }
        }
        Dst[i] = g_Frame[g_FrameOffset];
        g_FrameOffset = (g_FrameOffset + 1) % BlockAlign;
    }
    KeReleaseSpinLock(&g_RingLock, irql);
}

//=============================================================================
// Device
//=============================================================================
#pragma code_seg("INIT")
VOID TolmachukCtl_HookDispatch(_In_ PDRIVER_OBJECT DriverObject)
{
    KeInitializeSpinLock(&g_RingLock);

    // PortCls drivers own their dispatch table (SYSVAD hooks IRP_MJ_PNP the
    // same way), so writing MajorFunction here is intended. Called after
    // PnpHandler is installed, so PNP still reaches it for the PortCls FDO.
#pragma warning(push)
#pragma warning(disable: 28175 28168)
    // Every major function: an IRP of a kind we do not handle (READ, WRITE,
    // FLUSH, ...) aimed at the control device must never reach PortCls, which
    // would treat our device object as its own.
    for (ULONG i = 0; i <= IRP_MJ_MAXIMUM_FUNCTION; i++)
    {
        g_PcDispatch[i] = DriverObject->MajorFunction[i];
        DriverObject->MajorFunction[i] = TolmachukCtl_Dispatch;
    }
#pragma warning(pop)
}

#pragma code_seg("PAGE")
_Use_decl_annotations_
NTSTATUS TolmachukCtl_CreateDevice(PDRIVER_OBJECT DriverObject)
{
    PAGED_CODE();

    if (g_CtlDevice != NULL)
    {
        return STATUS_SUCCESS;  // one control device per driver
    }

    PSHORT ring = static_cast<PSHORT>(
        ExAllocatePool2(POOL_FLAG_NON_PAGED, TOLMACHUK_RING_CAPACITY * sizeof(SHORT), TOLMACHUKCTL_POOLTAG));
    if (ring == NULL)
    {
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    UNICODE_STRING name = RTL_CONSTANT_STRING(TOLMACHUK_CTL_DEVICE_NAME);
    UNICODE_STRING link = RTL_CONSTANT_STRING(TOLMACHUK_CTL_SYMLINK_NAME);
    // SYSTEM and Administrators: all; interactive users: read/write (tolmachukd
    // runs as the logged-on user).
    UNICODE_STRING sddl = RTL_CONSTANT_STRING(L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)");

    PDEVICE_OBJECT device = NULL;
    NTSTATUS status = IoCreateDeviceSecure(
        DriverObject, 0, &name, FILE_DEVICE_TOLMACHUK, FILE_DEVICE_SECURE_OPEN, FALSE,
        &sddl, &TolmachukCtlClassGuid, &device);
    if (!NT_SUCCESS(status))
    {
        ExFreePoolWithTag(ring, TOLMACHUKCTL_POOLTAG);
        return status;
    }

    status = IoCreateSymbolicLink(&link, &name);
    if (!NT_SUCCESS(status))
    {
        IoDeleteDevice(device);
        ExFreePoolWithTag(ring, TOLMACHUKCTL_POOLTAG);
        return status;
    }

    device->Flags |= DO_BUFFERED_IO;
    device->Flags &= ~DO_DEVICE_INITIALIZING;

    RingAttach(ring);
    g_CtlDevice = device;
    return STATUS_SUCCESS;
}

#pragma code_seg("PAGE")
_Use_decl_annotations_
VOID TolmachukCtl_DeleteDevice()
{
    PAGED_CODE();

    if (g_CtlDevice == NULL)
    {
        return;
    }

    UNICODE_STRING link = RTL_CONSTANT_STRING(TOLMACHUK_CTL_SYMLINK_NAME);
    IoDeleteSymbolicLink(&link);
    // With handles still open the object lives on until they close; IRPs for
    // it keep arriving at TolmachukCtl_Dispatch, which then has no ring.
    IoDeleteDevice(g_CtlDevice);
    g_CtlDevice = NULL;

    PSHORT ring = RingDetach();
    if (ring != NULL)
    {
        ExFreePoolWithTag(ring, TOLMACHUKCTL_POOLTAG);
    }
}

//=============================================================================
// Dispatch
//=============================================================================
#pragma code_seg()
_Use_decl_annotations_
NTSTATUS TolmachukCtl_Dispatch(PDEVICE_OBJECT DeviceObject, PIRP Irp)
{
    PIO_STACK_LOCATION stack = IoGetCurrentIrpStackLocation(Irp);

    if (DeviceObject->DeviceType != FILE_DEVICE_TOLMACHUK)
    {
        // The PortCls FDO.
        return g_PcDispatch[stack->MajorFunction](DeviceObject, Irp);
    }

    NTSTATUS status = STATUS_SUCCESS;
    ULONG_PTR info = 0;

    if (stack->MajorFunction == IRP_MJ_CREATE || stack->MajorFunction == IRP_MJ_CLOSE ||
        stack->MajorFunction == IRP_MJ_CLEANUP)
    {
        // Nothing to set up per handle.
    }
    else if (stack->MajorFunction != IRP_MJ_DEVICE_CONTROL)
    {
        status = STATUS_INVALID_DEVICE_REQUEST;
    }
    else
    {
        PVOID buffer = Irp->AssociatedIrp.SystemBuffer;
        ULONG inLen = stack->Parameters.DeviceIoControl.InputBufferLength;
        ULONG outLen = stack->Parameters.DeviceIoControl.OutputBufferLength;

        switch (stack->Parameters.DeviceIoControl.IoControlCode)
        {
        case IOCTL_TOLMACHUK_WRITE_PCM:
            if (outLen < sizeof(ULONG) || (inLen % sizeof(SHORT)) != 0 || (inLen > 0 && buffer == NULL))
            {
                status = STATUS_INVALID_PARAMETER;
                break;
            }
            else
            {
                // METHOD_BUFFERED: input and output share SystemBuffer; read
                // the samples before writing the result over them.
                ULONG count = min(inLen / (ULONG)sizeof(SHORT), (ULONG)TOLMACHUK_RING_CAPACITY);
                ULONG taken = count > 0 ? RingWrite(static_cast<const SHORT*>(buffer), count) : 0;
                *static_cast<PULONG>(buffer) = taken;
                info = sizeof(ULONG);
            }
            break;

        case IOCTL_TOLMACHUK_GET_STATUS:
            if (outLen < sizeof(TOLMACHUK_STATUS) || buffer == NULL)
            {
                status = STATUS_BUFFER_TOO_SMALL;
            }
            else
            {
                TOLMACHUK_STATUS st = {};
                KIRQL irql;
                KeAcquireSpinLock(&g_RingLock, &irql);
                st.Version = TOLMACHUK_IOCTL_VERSION;
                st.SampleRate = TOLMACHUK_RING_SAMPLE_RATE;
                st.CapacitySamples = g_Ring != NULL ? TOLMACHUK_RING_CAPACITY : 0;
                st.FillSamples = g_Fill;
                st.CaptureActive = g_CaptureActive ? 1 : 0;
                st.Underruns = g_Underruns;
                st.Overruns = g_Overruns;
                KeReleaseSpinLock(&g_RingLock, irql);
                RtlCopyMemory(buffer, &st, sizeof(st));
                info = sizeof(st);
            }
            break;

        case IOCTL_TOLMACHUK_RESET:
            RingReset();
            break;

        default:
            status = STATUS_INVALID_DEVICE_REQUEST;
            break;
        }
    }
    Irp->IoStatus.Status = status;
    Irp->IoStatus.Information = info;
    IoCompleteRequest(Irp, IO_NO_INCREMENT);
    return status;
}

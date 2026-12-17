use super::*;
use std::sync::OnceLock;

enum Status {
    Disabled,
    Unavailable,
    Enabled,
}

static STATUS: OnceLock<Status> = OnceLock::new();

pub(super) fn initialize(requested: bool) -> Result<()> {
    let status = STATUS.get_or_init(|| {
        if !requested && !cfg!(test) {
            return Status::Disabled;
        }
        let mut debug: Option<ID3D12Debug1> = None;
        // SAFETY: process-wide initialization is serialized before any RHI
        // device creation. The typed output slot is owned by this call.
        unsafe {
            let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
            if D3D12GetDebugInterface(&mut settings).is_ok()
                && let Some(settings) = settings
            {
                settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                if let Ok(settings) = settings.cast::<ID3D12DeviceRemovedExtendedDataSettings1>() {
                    settings.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                }
            }
            if D3D12GetDebugInterface(&mut debug).is_err() {
                return Status::Unavailable;
            }
            let Some(debug) = debug else {
                return Status::Unavailable;
            };
            debug.EnableDebugLayer();
            debug.SetEnableGPUBasedValidation(true);
        }
        Status::Enabled
    });
    if requested && matches!(status, Status::Disabled) {
        return Err(RhiError::Invalid(
            "enable D3D12 validation before first device creation",
        ));
    }
    Ok(())
}

pub(super) struct Messages {
    queue: ID3D12InfoQueue,
    cursor: Cell<u64>,
}

pub(super) fn messages(device: &ID3D12Device) -> Result<Option<Messages>> {
    if !matches!(STATUS.get(), Some(Status::Enabled)) {
        return Ok(None);
    }
    Ok(Some(Messages {
        queue: device.cast()?,
        cursor: Cell::new(0),
    }))
}

impl Messages {
    /// GPU-assisted validation messages arrive asynchronously. Consume only
    /// after the submission fence, without clearing another wrapper's queue.
    pub(super) fn check(&self) -> Result<()> {
        // SAFETY: the info queue lives through both GetMessage calls. The first
        // reports the required size; the second fills aligned storage with the
        // message and its description, which we consume before freeing it.
        unsafe {
            let end = self.queue.GetNumStoredMessagesAllowedByRetrievalFilter();
            for i in self.cursor.get()..end {
                let mut bytes = 0;
                self.queue.GetMessage(i, None, &mut bytes)?;
                let mut storage = vec![
                    D3D12_MESSAGE::default();
                    bytes.div_ceil(size_of::<D3D12_MESSAGE>()).max(1)
                ];
                self.queue
                    .GetMessage(i, Some(storage.as_mut_ptr()), &mut bytes)?;
                let message = storage[0];
                if matches!(
                    message.Severity,
                    D3D12_MESSAGE_SEVERITY_ERROR | D3D12_MESSAGE_SEVERITY_CORRUPTION
                ) {
                    if !message.pDescription.is_null() {
                        let text = std::slice::from_raw_parts(
                            message.pDescription,
                            message.DescriptionByteLength,
                        );
                        eprintln!("D3D12 validation failed: {}", String::from_utf8_lossy(text));
                    }
                    return Err(RhiError::Driver("D3D12 debug layer reported an error"));
                }
            }
            self.cursor.set(end);
        }
        Ok(())
    }
}

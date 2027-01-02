//! Asks Windows for the sound of one program, or of everything but one.

use std::sync::{Arc, Mutex};

use windows::core::{implement, Interface, HRESULT, PROPVARIANT};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioClient, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
};
use windows::Win32::System::Com::{IAgileObject, IAgileObject_Impl};

use super::listener::Event;

/// Where Windows leaves the stream of a program, from a thread of its own.
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Activated {
    done: Event,
    client: Arc<Mutex<Option<IAudioClient>>>,
}

impl IAgileObject_Impl for Activated_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, op: Option<&IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let (mut result, mut found) = (HRESULT(0), None);
        unsafe {
            if op.is_some_and(|op| op.GetActivateResult(&mut result, &mut found).is_ok()) && result.is_ok() {
                if let Ok(mut client) = self.client.lock() {
                    *client = found.and_then(|f| f.cast().ok());
                }
            }
        }
        self.done.set();
        Ok(())
    }
}

/// A PROPVARIANT that points to some bytes (VT_BLOB).
#[repr(C)]
struct Blob {
    kind: u16,
    reserved: [u16; 3],
    size: u32,
    data: *mut AUDIOCLIENT_ACTIVATION_PARAMS,
}

pub(super) unsafe fn activate_program(pid: u32, only: bool) -> windows::core::Result<IAudioClient> {
    let done = Event::new()?;
    // Windows hands it over on a thread of its own, and the audio client may be
    // used on any thread.
    #[allow(clippy::arc_with_non_send_sync)]
    let client = Arc::new(Mutex::new(None));
    let handler: IActivateAudioInterfaceCompletionHandler =
        Activated { done: done.clone(), client: client.clone() }.into();
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: if only {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                } else {
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                },
            },
        },
    };
    let blob = Blob {
        kind: 65,
        reserved: [0; 3],
        size: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: &mut params,
    };
    let _op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some((&blob as *const Blob).cast::<PROPVARIANT>()),
        &handler,
    )?;
    let answered = done.wait(3_000);
    let client = client.lock().ok().and_then(|mut c| c.take()).filter(|_| answered);
    client.ok_or_else(|| E_FAIL.into())
}

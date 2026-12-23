//! Scheduled tasks, through the Task Scheduler of Windows itself.

use windows::core::{Result, BSTR, VARIANT};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
};

use crate::mf::Com;

/// Does something with the folder all our tasks are in.
fn in_folder<T>(act: impl FnOnce(&ITaskFolder) -> Result<T>) -> Result<T> {
    // Dropped last, after everything that uses it.
    let _com = Com::start();
    let nothing = VARIANT::default();
    // SAFETY: plain calls; the values live until they return.
    let folder = unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        // This PC, as the user we run as.
        service.Connect(&nothing, &nothing, &nothing, &nothing)?;
        service.GetFolder(&BSTR::from("\\"))?
    };
    act(&folder)
}

/// The task as XML, or `None` when there is none.
pub fn xml_of(name: &str) -> Option<String> {
    // SAFETY: plain calls.
    in_folder(|folder| unsafe { folder.GetTask(&BSTR::from(name))?.Xml() }).ok().map(|xml| xml.to_string())
}

/// Makes the task, or replaces the one of that name.
pub fn create(name: &str, xml: &str) -> Result<()> {
    let nothing = VARIANT::default();
    in_folder(|folder| {
        // SAFETY: plain call; who it is for is in the XML.
        unsafe {
            folder.RegisterTask(
                &BSTR::from(name),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &nothing,
                &nothing,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &nothing,
            )
        }
        .map(drop)
    })
}

pub fn run(name: &str) -> Result<()> {
    // SAFETY: plain calls.
    in_folder(|folder| unsafe { folder.GetTask(&BSTR::from(name))?.Run(&VARIANT::default()) }.map(drop))
}

pub fn delete(name: &str) -> Result<()> {
    // SAFETY: plain call.
    in_folder(|folder| unsafe { folder.DeleteTask(&BSTR::from(name), 0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a trigger, so it needs no administrator rights and never starts
    /// by itself.
    #[test]
    fn a_task_comes_runs_and_goes() {
        let name = format!("RewarpTest{}", std::process::id());
        let done = std::env::temp_dir().join(format!("{name}-Größe"));
        let _ = std::fs::remove_dir(&done);
        let cmd = crate::win_ffi::system_exe("cmd.exe");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Settings><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries></Settings>
  <Actions><Exec><Command>{}</Command><Arguments>/c mkdir "{}"</Arguments></Exec></Actions>
</Task>"#,
            cmd.display(),
            done.display()
        );
        assert_eq!(xml_of(&name), None);
        assert!(run(&name).is_err() && delete(&name).is_err());
        create(&name, &xml).unwrap();
        create(&name, &xml).unwrap();
        let kept = xml_of(&name);
        let ran = run(&name);
        let came = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            done.is_dir()
        });
        delete(&name).unwrap();
        let _ = std::fs::remove_dir(&done);
        assert!(kept.unwrap().contains("Größe"), "letters outside ASCII stay whole");
        ran.unwrap();
        assert!(came, "it did not run");
        assert_eq!(xml_of(&name), None);
    }
}

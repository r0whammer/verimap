//! The few Windows calls that have no safe form, in one place.
//!
//! Every other crate forbids `unsafe`. This one wraps two calls that the
//! standard library does not offer and gives them a safe form. On other
//! systems both report [`io::ErrorKind::Unsupported`].

use std::io;
use std::path::Path;

/// Makes Windows end every program this process starts from now on, and the
/// programs those start, as soon as this process ends for any reason: when it
/// finishes, crashes, is cancelled with Ctrl+C or is ended in the Task Manager.
///
/// It lasts until the process ends and cannot be undone.
pub fn end_children_with_this_process() -> io::Result<()> {
    system::end_children_with_this_process()
}

/// Bytes that this user can still write on the drive that holds `folder`,
/// which must exist.
pub fn free_space(folder: &Path) -> io::Result<u64> {
    system::free_space(folder)
}

#[cfg(not(windows))]
mod system {
    use std::io;
    use std::path::Path;

    pub fn end_children_with_this_process() -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn free_space(_: &Path) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub fn end_children_with_this_process() -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = u32::try_from(size_of_val(&limits)).map_err(io::Error::other)?;

        // SAFETY: both pointers may be null: default security and no name.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `job` is the open job from above, and `limits` is the struct
        // that this information class asks for, with its exact size.
        let set = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size,
            )
        };
        // SAFETY: it takes nothing and returns a constant that needs no closing.
        let this = unsafe { GetCurrentProcess() };
        // SAFETY: both handles are valid here.
        if set == 0 || unsafe { AssignProcessToJobObject(job, this) } == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: `job` is open and is not used after this. This process is
            // not in it, so closing it ends nothing.
            unsafe { CloseHandle(job) };
            return Err(error);
        }
        // The handle stays open on purpose. Windows closes it when this process
        // ends, and that is what ends the others.
        Ok(())
    }

    pub fn free_space(folder: &Path) -> io::Result<u64> {
        let mut name: Vec<u16> = folder.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        name.push(0);
        let mut free = 0;
        // SAFETY: `name` ends with a zero and lives through the call, `free` is
        // a valid place for a u64, and the other two may be null.
        let done = unsafe {
            GetDiskFreeSpaceExW(name.as_ptr(), &mut free, ptr::null_mut(), ptr::null_mut())
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(free)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(windows))]
    #[test]
    fn other_systems_say_that_they_cannot() {
        let error = super::end_children_with_this_process().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        let error = super::free_space(".".as_ref()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    }

    #[cfg(windows)]
    mod on_windows {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        const ROLE: &str = "VERIMAP_WINDOWS_TEST_ROLE";
        const THIS: &str = "tests::on_windows::programs_end_with_the_process_that_started_them";

        fn running(id: &str) -> bool {
            let list = Command::new("tasklist")
                .args(["/NH", "/FI", &format!("PID eq {id}")])
                .output()
                .unwrap();
            String::from_utf8_lossy(&list.stdout).contains(&format!(" {id} "))
        }

        /// The test starts itself as "middle", which starts a ping that would run
        /// for two minutes. Ending the middle must end the ping.
        #[test]
        fn programs_end_with_the_process_that_started_them() {
            if std::env::var_os(ROLE).is_some() {
                crate::end_children_with_this_process().unwrap();
                let mut ping = Command::new("ping")
                    .args(["-n", "120", "127.0.0.1"])
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap();
                println!("\nstarted {}", ping.id());
                ping.wait().unwrap();
            }
            let mut middle = Command::new(std::env::current_exe().unwrap())
                .args([THIS, "--exact", "--nocapture"])
                .env(ROLE, "middle")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let ping = BufReader::new(middle.stdout.take().unwrap())
                .lines()
                .find_map(|line| line.unwrap().strip_prefix("started ").map(String::from))
                .unwrap();
            assert!(running(&ping));
            middle.kill().unwrap();
            middle.wait().unwrap();
            let since = Instant::now();
            while running(&ping) {
                assert!(since.elapsed() < Duration::from_secs(10), "{ping} survived");
            }
        }

        #[test]
        fn free_space_is_known_only_for_folders_that_exist() {
            assert!(crate::free_space(&std::env::temp_dir()).unwrap() > 0);
            assert!(crate::free_space("Q:\\not\\here".as_ref()).is_err());
            assert!(crate::free_space("nul\0inside".as_ref()).is_err());
        }
    }
}

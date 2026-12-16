//! The desktop client's scheduling priority. On Windows the process asks for
//! the above-normal priority class at launch, so busy background programs (a
//! game launcher, a browser, a voice chat) and tools that lower the priority
//! of whatever uses much CPU (Process Lasso's ProBalance) cannot take its
//! cores for tens of milliseconds: a frame hitch. A priority already raised
//! (high, realtime) is kept. Other systems are left as they are: raising a
//! process there needs privileges.

/// Raise the process to above-normal priority where it is lower. Never fatal:
/// a refusal is logged and the client runs at the priority it has.
pub fn raise() {
    #[cfg(windows)]
    windows::raise();
}

#[cfg(windows)]
mod windows {
    use bevy::log::{info, warn};
    use windows_sys::Win32::System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess,
        GetPriorityClass, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, SetPriorityClass,
    };

    pub(super) fn raise() {
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle to this process;
        // it needs no closing and stays valid for both calls.
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: a valid process handle (above); 0 means failure.
        let current = unsafe { GetPriorityClass(process) };
        if ![
            IDLE_PRIORITY_CLASS,
            BELOW_NORMAL_PRIORITY_CLASS,
            NORMAL_PRIORITY_CLASS,
        ]
        .contains(&current)
        {
            info!(class = current, "Process priority kept");
            return;
        }
        // SAFETY: a valid process handle (above) and a priority class constant.
        if unsafe { SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS) } == 0 {
            let error = std::io::Error::last_os_error();
            warn!(%error, "Could not raise the process priority");
        } else {
            info!("Process priority raised to above normal");
        }
    }
}

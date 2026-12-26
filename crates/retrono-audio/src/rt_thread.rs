/// RAII guard that elevates the calling audio-output thread to real-time priority
/// and restores timer resolution / multimedia scheduling class on exit.
pub struct RtThreadGuard {
    #[cfg(target_os = "windows")]
    mmcss_handle: *mut core::ffi::c_void,
    #[cfg(target_os = "windows")]
    timer_active: bool,
}

#[cfg(target_os = "windows")]
mod win {
    use core::ffi::c_void;

    #[link(name = "avrt")]
    unsafe extern "system" {
        pub fn AvSetMmThreadCharacteristicsW(
            task_name: *const u16,
            task_index: *mut u32,
        ) -> *mut c_void;
        pub fn AvSetMmThreadPriority(handle: *mut c_void, priority: i32) -> i32;
        pub fn AvRevertMmThreadCharacteristics(handle: *mut c_void) -> i32;
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        pub fn timeBeginPeriod(period: u32) -> u32;
        pub fn timeEndPeriod(period: u32) -> u32;
    }

    pub const PRO_AUDIO: [u16; 10] = [
        b'P' as u16,
        b'r' as u16,
        b'o' as u16,
        b' ' as u16,
        b'A' as u16,
        b'u' as u16,
        b'd' as u16,
        b'i' as u16,
        b'o' as u16,
        0,
    ];
    pub const AVRT_PRIORITY_CRITICAL: i32 = 2;
}

#[cfg(target_os = "macos")]
mod mac {
    unsafe extern "C" {
        pub fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    pub const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
}

#[cfg(all(unix, not(target_os = "macos")))]
mod unix {
    #[repr(C)]
    pub struct SchedParam {
        pub sched_priority: i32,
    }

    unsafe extern "C" {
        pub fn pthread_self() -> usize;
        pub fn pthread_setschedparam(
            thread: usize,
            policy: i32,
            param: *const SchedParam,
        ) -> i32;
        pub fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }

    pub const SCHED_RR: i32 = 2;
    pub const PRIO_PROCESS: i32 = 0;
}

pub fn enter_audio_realtime() -> RtThreadGuard {
    #[cfg(target_os = "windows")]
    {
        let mut task_index: u32 = 0;
        let handle = unsafe { win::AvSetMmThreadCharacteristicsW(win::PRO_AUDIO.as_ptr(), &mut task_index) };
        if !handle.is_null() {
            unsafe {
                let _ = win::AvSetMmThreadPriority(handle, win::AVRT_PRIORITY_CRITICAL);
            }
        }
        let timer_active = unsafe { win::timeBeginPeriod(1) } == 0;
        RtThreadGuard {
            mmcss_handle: handle,
            timer_active,
        }
    }

    #[cfg(target_os = "macos")]
    {
        unsafe {
            let _ = mac::pthread_set_qos_class_self_np(mac::QOS_CLASS_USER_INTERACTIVE, 0);
        }
        RtThreadGuard {}
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let param = unix::SchedParam { sched_priority: 20 };
        let rc = unsafe { unix::pthread_setschedparam(unix::pthread_self(), unix::SCHED_RR, &param) };
        if rc != 0 {
            unsafe {
                let _ = unix::setpriority(unix::PRIO_PROCESS, 0, -10);
            }
        }
        RtThreadGuard {}
    }

    #[cfg(not(any(target_os = "windows", unix)))]
    {
        RtThreadGuard {}
    }
}

impl Drop for RtThreadGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if !self.mmcss_handle.is_null() {
                unsafe {
                    let _ = win::AvRevertMmThreadCharacteristics(self.mmcss_handle);
                }
                self.mmcss_handle = core::ptr::null_mut();
            }
            if self.timer_active {
                unsafe {
                    let _ = win::timeEndPeriod(1);
                }
                self.timer_active = false;
            }
        }
    }
}

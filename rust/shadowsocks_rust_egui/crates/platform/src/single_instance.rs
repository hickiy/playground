#[cfg(windows)]
mod imp {
    use ss_client_core::PlatformError;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
            WaitForSingleObject,
        },
    };

    const MUTEX_NAME: &str = "Local\\SsClient.SingleInstance.Mutex";
    const SHOW_EVENT_NAME: &str = "Local\\SsClient.SingleInstance.Show";

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct SingleInstance {
        mutex: HANDLE,
        show_event: HANDLE,
    }

    impl SingleInstance {
        /// Returns `None` when another instance is already running; in that case
        /// the existing instance is signaled to show its window.
        pub fn acquire() -> Result<Option<Self>, PlatformError> {
            let mutex_name = wide(MUTEX_NAME);
            let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
            if mutex.is_null() {
                return Err(PlatformError::new(format!(
                    "创建单实例互斥量失败: {}",
                    std::io::Error::last_os_error()
                )));
            }

            let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if already_exists {
                unsafe {
                    CloseHandle(mutex);
                }

                let event_name = wide(SHOW_EVENT_NAME);
                let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr()) };
                if !event.is_null() {
                    unsafe {
                        SetEvent(event);
                        CloseHandle(event);
                    }
                }
                return Ok(None);
            }

            let event_name = wide(SHOW_EVENT_NAME);
            let show_event = unsafe { CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr()) };
            if show_event.is_null() {
                let err = std::io::Error::last_os_error();
                unsafe {
                    CloseHandle(mutex);
                }
                return Err(PlatformError::new(format!("创建单实例唤醒事件失败: {err}")));
            }

            Ok(Some(Self { mutex, show_event }))
        }

        pub fn poll_activate(&self) -> bool {
            unsafe { WaitForSingleObject(self.show_event, 0) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for SingleInstance {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.show_event);
                CloseHandle(self.mutex);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use ss_client_core::PlatformError;

    pub struct SingleInstance;

    impl SingleInstance {
        pub fn acquire() -> Result<Option<Self>, PlatformError> {
            Ok(Some(Self))
        }

        pub fn poll_activate(&self) -> bool {
            false
        }
    }
}

pub use imp::SingleInstance;

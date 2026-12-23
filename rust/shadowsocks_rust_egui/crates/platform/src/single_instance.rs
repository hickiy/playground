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

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::{File, OpenOptions, TryLockError};
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    use ss_client_core::PlatformError;

    pub struct SingleInstance {
        _lock_file: File,
        listener: UnixListener,
        socket_path: PathBuf,
    }

    fn default_paths() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir();
        (dir.join("ss-client.lock"), dir.join("ss-client.sock"))
    }

    impl SingleInstance {
        /// Returns `None` when another instance is already running; in that case
        /// the existing instance is signaled to show its window.
        pub fn acquire() -> Result<Option<Self>, PlatformError> {
            let (lock_path, socket_path) = default_paths();
            Self::acquire_at(&lock_path, &socket_path)
        }

        fn acquire_at(lock_path: &Path, socket_path: &Path) -> Result<Option<Self>, PlatformError> {
            let lock_file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(lock_path)
                .map_err(|err| PlatformError::new(format!("打开单实例锁文件失败: {err}")))?;

            match lock_file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    if let Ok(mut stream) = UnixStream::connect(socket_path) {
                        let _ = stream.write_all(b"show\n");
                    }
                    return Ok(None);
                }
                Err(TryLockError::Error(err)) => {
                    return Err(PlatformError::new(format!("获取单实例锁失败: {err}")));
                }
            }

            let _ = std::fs::remove_file(socket_path);
            let listener = UnixListener::bind(socket_path)
                .map_err(|err| PlatformError::new(format!("创建单实例监听失败: {err}")))?;
            listener
                .set_nonblocking(true)
                .map_err(|err| PlatformError::new(format!("设置单实例监听非阻塞失败: {err}")))?;

            Ok(Some(Self {
                _lock_file: lock_file,
                listener,
                socket_path: socket_path.to_owned(),
            }))
        }

        pub fn poll_activate(&self) -> bool {
            let mut activated = false;
            loop {
                match self.listener.accept() {
                    Ok((_stream, _)) => activated = true,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            activated
        }
    }

    impl Drop for SingleInstance {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    #[cfg(test)]
    mod tests {
        use tempfile::tempdir;

        use super::*;

        #[test]
        fn second_instance_signals_the_first() {
            let dir = tempdir().unwrap();
            let lock_path = dir.path().join("ss-client.lock");
            let socket_path = dir.path().join("ss-client.sock");

            let first = SingleInstance::acquire_at(&lock_path, &socket_path)
                .unwrap()
                .expect("first instance should acquire the lock");
            assert!(!first.poll_activate());

            let second = SingleInstance::acquire_at(&lock_path, &socket_path).unwrap();
            assert!(second.is_none());
            assert!(first.poll_activate());
            assert!(!first.poll_activate());

            drop(first);
            assert!(!socket_path.exists());
            let third = SingleInstance::acquire_at(&lock_path, &socket_path)
                .unwrap()
                .expect("lock should be released after drop");
            drop(third);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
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

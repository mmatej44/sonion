//! Keeps the screen on during a film.

/// The screen stays on as long as this exists.
pub struct Awake {
    _guard: platform::Guard,
}

impl Awake {
    /// Asks the system to keep the screen on. Without an answer, it simply may turn off.
    pub fn new(spawner: &crate::work::Spawner) -> Self {
        Self {
            _guard: platform::Guard::new(spawner),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use crate::work::{Spawner, Task};

    /// The desktop forgets the request when the connection inside this task closes.
    pub struct Guard {
        _connection: Task<()>,
    }

    impl Guard {
        pub fn new(spawner: &Spawner) -> Self {
            let request = async {
                if let Err(err) = inhibit().await {
                    tracing::debug!("the screen may turn off: {err}");
                }
            };
            Self {
                _connection: spawner.start(request),
            }
        }
    }

    async fn inhibit() -> zbus::Result<()> {
        let connection = zbus::Connection::session().await?;
        let reply = connection
            .call_method(
                Some("org.freedesktop.ScreenSaver"),
                "/org/freedesktop/ScreenSaver",
                Some("org.freedesktop.ScreenSaver"),
                "Inhibit",
                &("sonion", "Playing a video"),
            )
            .await?;
        let _cookie: u32 = reply.body().deserialize()?;
        std::future::pending::<()>().await;
        drop(connection);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use crate::work::Spawner;

    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_REQUIRED: u32 = 0x0000_0001;
    const DISPLAY_REQUIRED: u32 = 0x0000_0002;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }

    /// The state belongs to the thread, so this stays where it was made.
    pub struct Guard(std::marker::PhantomData<*const ()>);

    impl Guard {
        pub fn new(_spawner: &Spawner) -> Self {
            // SAFETY: only sets flags of the calling thread.
            unsafe { SetThreadExecutionState(CONTINUOUS | SYSTEM_REQUIRED | DISPLAY_REQUIRED) };
            Self(std::marker::PhantomData)
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: as above, back to normal.
            unsafe { SetThreadExecutionState(CONTINUOUS) };
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::process::{Child, Command, Stdio};

    use crate::work::Spawner;

    /// The system's own tool for this. It also ends when sonion does.
    pub struct Guard(Option<Child>);

    impl Guard {
        pub fn new(_spawner: &Spawner) -> Self {
            let child = Command::new("/usr/bin/caffeinate")
                .args(["-d", "-i", "-w", &std::process::id().to_string()])
                .stdin(Stdio::null())
                .spawn();
            Self(child.ok())
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(child) = &mut self.0 {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    pub struct Guard;

    impl Guard {
        pub fn new(_spawner: &crate::work::Spawner) -> Self {
            Self
        }
    }
}

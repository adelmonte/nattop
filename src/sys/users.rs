//! uid → user name, read once from /etc/passwd.

use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct Users {
    names: HashMap<u32, Arc<str>>,
}

impl Users {
    pub fn load() -> Self {
        let mut names = HashMap::new();
        for line in super::util::read("/etc/passwd").unwrap_or_default().lines() {
            let mut f = line.split(':');
            if let (Some(name), Some(_), Some(uid)) = (f.next(), f.next(), f.next())
                && let Ok(uid) = uid.parse()
            {
                names.insert(uid, Arc::from(name));
            }
        }
        Self { names }
    }

    pub fn name(&mut self, uid: u32) -> Arc<str> {
        self.names.entry(uid).or_insert_with(|| Arc::from(uid.to_string())).clone()
    }
}

/// The uid nattop runs as, to tell "my" processes from everyone else's.
pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

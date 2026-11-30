//! Recent values for the pinned graphs.

use std::collections::VecDeque;

use crate::sys::Snapshot;

/// Enough for a full-width graph on a very wide terminal.
const CAP: usize = 600;

#[derive(Debug, Default)]
pub struct Series(VecDeque<f64>);

impl Series {
    pub fn push(&mut self, v: f64) {
        if self.0.len() == CAP {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    /// The newest `n` values, oldest first.
    pub fn last(&self, n: usize) -> impl Iterator<Item = f64> + '_ {
        self.0.iter().skip(self.0.len().saturating_sub(n)).copied()
    }

    pub fn max_last(&self, n: usize) -> f64 {
        self.last(n).fold(0.0, f64::max)
    }
}

#[derive(Debug, Default)]
pub struct History {
    pub cpu: Series,
    pub mem: Series,
    pub rx: Series,
    pub tx: Series,
    pub read: Series,
    pub write: Series,
    pub gpu: Series,
}

impl History {
    pub fn push(&mut self, s: &Snapshot) {
        self.cpu.push(s.cpu.total as f64);
        self.mem.push(s.mem.used_pct() as f64);
        self.rx.push(s.net_rx());
        self.tx.push(s.net_tx());
        self.read.push(s.disk_read());
        self.write.push(s.disk_write());
        if let Some(g) = &s.gpu {
            self.gpu.push(g.busy as f64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_and_slices() {
        let mut s = Series::default();
        for i in 0..CAP + 5 {
            s.push(i as f64);
        }
        assert_eq!(s.0.len(), CAP);
        assert_eq!(s.last(2).collect::<Vec<_>>(), vec![(CAP + 3) as f64, (CAP + 4) as f64]);
        assert_eq!(s.max_last(3), (CAP + 4) as f64);
    }
}

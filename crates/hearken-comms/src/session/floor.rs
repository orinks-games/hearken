//! One talk burst at a time on numbered channels. A late grant must never
//! re-enable a released key or a microphone on a different frequency.
use hearken_rooms::live::{FloorStatus, LiveCommand, LiveError};
use std::collections::VecDeque;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Waiting,
    Holding,
    Busy,
}

#[derive(Default)]
pub(super) struct Floor {
    key: u32,
    phase: Phase,
    // Keep at most 120 ms of the first syllable while awaiting a grant.
    pending: VecDeque<Vec<u8>>,
}

impl Floor {
    pub fn holding(&self) -> bool {
        self.phase == Phase::Holding
    }

    pub fn release(&mut self) -> Option<LiveCommand> {
        self.pending.clear();
        let release = matches!(self.phase, Phase::Waiting | Phase::Holding);
        self.phase = Phase::Idle;
        release.then_some(LiveCommand::Release { key: self.key })
    }

    pub fn reply(&mut self, key: u32, status: FloorStatus) -> bool {
        if key != self.key || self.phase == Phase::Idle {
            return false;
        }
        match status {
            FloorStatus::Granted if self.phase == Phase::Waiting => self.phase = Phase::Holding,
            FloorStatus::Busy | FloorStatus::Expired => {
                self.phase = Phase::Busy;
                self.pending.clear();
            }
            _ => return false,
        }
        true
    }

    pub fn capture(
        &mut self,
        packet: Vec<u8>,
        mut send: impl FnMut(LiveCommand) -> Result<(), LiveError>,
    ) -> Result<(), LiveError> {
        if self.phase == Phase::Idle {
            self.key = self.key.wrapping_add(1);
            send(LiveCommand::Claim { key: self.key })?;
            self.phase = Phase::Waiting;
        }
        if self.phase != Phase::Busy {
            if self.pending.len() == 6 {
                self.pending.pop_front();
            }
            self.pending.push_back(packet);
        }
        Ok(())
    }

    pub fn next(&mut self) -> Option<Vec<u8>> {
        if self.holding() {
            self.pending.pop_front()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_frames_before_grant_or_after_release() {
        let mut floor = Floor::default();
        let mut requests = 0;
        for i in 0..8 {
            floor
                .capture(vec![i], |c| {
                    assert!(matches!(c, LiveCommand::Claim { key: 1 }));
                    requests += 1;
                    Ok(())
                })
                .unwrap();
            assert!(floor.next().is_none());
        }
        assert_eq!(requests, 1);
        assert!(floor.reply(1, FloorStatus::Granted));
        assert_eq!(floor.next(), Some(vec![2]));
        assert!(matches!(
            floor.release(),
            Some(LiveCommand::Release { key: 1 })
        ));
        assert!(!floor.reply(1, FloorStatus::Granted));
        assert!(floor.next().is_none());
        floor.capture(vec![9], |_| Ok(())).unwrap();
        assert!(!floor.reply(1, FloorStatus::Granted));
        assert!(floor.reply(2, FloorStatus::Busy));
        floor
            .capture(vec![10], |_| panic!("re-requested on a held key"))
            .unwrap();
        assert!(floor.next().is_none());
        assert!(floor.release().is_none());
        floor.capture(vec![11], |_| Ok(())).unwrap();
        assert!(floor.reply(3, FloorStatus::Granted));
        assert_eq!(floor.next(), Some(vec![11]));
        assert!(floor.reply(3, FloorStatus::Expired));
        assert!(!floor.holding());
    }
}

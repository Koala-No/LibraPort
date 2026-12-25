use serde::Serialize;
use std::collections::HashSet;
#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
pub enum Phase {
    Triaging,
    Planning,
    Executing,
    Consulting,
    Reviewing,
    Done,
    NeedsHuman,
}
use Phase::*;
#[derive(Serialize)]
pub struct Judge {
    pub phase: Phase,
    pub writer: String,
    pub hops: u32,
    pub max_hops: u32,
    failures: u32,
    seen: HashSet<String>,
}
impl Judge {
    pub fn new(writer: &str, max_hops: u32) -> Self {
        Self {
            phase: Triaging,
            writer: writer.into(),
            hops: 0,
            max_hops,
            failures: 0,
            seen: HashSet::new(),
        }
    }
    pub fn seat(&self) -> &str {
        match self.phase {
            Planning => "Planner",
            Executing => &self.writer,
            Consulting if self.writer == "Specialist" => "Planner",
            Consulting => "Specialist",
            _ => "Judge",
        }
    }
    pub fn advance(&mut self, simple: bool, consult: bool, error: Option<&str>) {
        if matches!(self.phase, Done | NeedsHuman) {
            return;
        }
        if let Some(reason) = error {
            self.failures += 1;
            if self.failures < 2 && self.seen.insert(reason.trim().into()) && !consult {
                return;
            }
        }
        self.failures = 0;
        self.phase = if consult || error.is_some() {
            if self.hops >= self.max_hops {
                NeedsHuman
            } else {
                self.hops += 1;
                Consulting
            }
        } else {
            match self.phase {
                Triaging if simple => Done,
                Triaging => Planning,
                Planning | Consulting => Executing,
                Executing => Reviewing,
                Reviewing => Done,
                p => p,
            }
        };
    }
}
#[test]
fn mock_failure_loop() {
    let mut j = Judge::new("Executor", 3);
    j.advance(false, false, None);
    j.advance(false, false, None);
    for i in 0..3 {
        j.advance(false, false, Some(&format!("mock build {i}")));
        assert_eq!(j.phase, Executing);
        j.advance(false, false, Some("test"));
        assert_eq!(j.phase, Consulting);
        j.advance(false, false, None);
    }
    j.advance(false, true, None);
    assert_eq!(j.phase, NeedsHuman);
    assert_eq!(j.hops, 3);
}

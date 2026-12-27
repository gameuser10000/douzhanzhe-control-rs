//! 单核降压极限搜索：纯逻辑状态机，不碰硬件，可随断点文件保存。
//!
//! 先用短测按步长下探并二分，快速圈定大致极限；再对临界档做长测。
//! 长测失败时向上退并二分，最终长测通过档与已知失败档只差 1 档才算找到极限。
//! 0 档视为已知稳定（开测前会单独验证）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Depth {
    Quick,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Probe(i32, Depth),
    /// 找到极限：长测通过的最低档（0 表示没有任何负档稳定）
    Limit(i32),
    /// 一路通过到设定下限，真实极限可能更低
    Floor(i32),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreSearch {
    /// 目前要确认的候选档
    candidate: i32,
    /// 已知失败的最高档
    pub fail: Option<i32>,
    /// 长测通过的最低档
    pub full_pass: Option<i32>,
    /// 长测失败过，之后只用长测
    full_only: bool,
}

impl CoreSearch {
    pub fn started(&self) -> bool {
        *self != Self::default()
    }

    pub fn next(&self, step: i32, floor: i32) -> Next {
        let step = step.max(1);
        let floor = floor.min(-1);
        let Some(fail) = self.fail else {
            if self.candidate > floor {
                return Next::Probe((self.candidate - step).max(floor), Depth::Quick);
            }
            return match self.full_pass {
                Some(p) if p <= floor => Next::Floor(p),
                _ => Next::Probe(self.candidate.max(floor), Depth::Full),
            };
        };
        if !self.full_only && self.candidate - fail > 1 {
            return Next::Probe(midpoint(fail, self.candidate), Depth::Quick);
        }
        match self.full_pass {
            None if self.candidate == 0 => Next::Limit(0),
            None => Next::Probe(self.candidate, Depth::Full),
            Some(p) if self.candidate < p => Next::Probe(self.candidate, Depth::Full),
            Some(p) if p - fail > 1 => Next::Probe(midpoint(fail, p), Depth::Full),
            Some(p) => Next::Limit(p),
        }
    }

    pub fn passed(&mut self, mv: i32, depth: Depth) {
        self.candidate = mv;
        if depth == Depth::Full {
            self.full_pass = Some(mv);
        }
    }

    /// 测试报错或死机重启都按失败处理
    pub fn failed(&mut self, mv: i32, depth: Depth) {
        self.fail = Some(self.fail.map_or(mv, |f| f.max(mv)));
        if depth == Depth::Full {
            self.full_only = true;
            self.candidate = match self.full_pass {
                Some(p) => p,
                None if mv >= -1 => 0,
                None => (mv + 2).min(-1),
            };
        }
    }
}

fn midpoint(lo: i32, hi: i32) -> i32 {
    lo + (hi - lo) / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// quick_limit / full_limit：短测、长测各自能通过的最低档
    fn simulate(step: i32, floor: i32, quick_limit: i32, full_limit: i32) -> (Next, usize, usize) {
        let mut s = CoreSearch::default();
        let (mut quick, mut full) = (0, 0);
        for _ in 0..200 {
            match s.next(step, floor) {
                Next::Probe(mv, depth) => {
                    assert!((floor..0).contains(&mv), "越界档位 {mv}");
                    let limit = match depth {
                        Depth::Quick => { quick += 1; quick_limit }
                        Depth::Full => { full += 1; full_limit }
                    };
                    if mv >= limit { s.passed(mv, depth) } else { s.failed(mv, depth) }
                    // 每一步都经过断点文件往返
                    s = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
                }
                done => return (done, quick, full),
            }
        }
        panic!("搜索未收敛 step={step} floor={floor} q={quick_limit} f={full_limit}");
    }

    #[test]
    fn finds_exact_limit_for_every_core_quality() {
        for floor in [-25, -30, -50] {
            for step in [2, 5, 10] {
                for full_limit in -60..=0 {
                    for gap in [0, 1, 2, 3, 6, 12] {
                        let (got, _, _) = simulate(step, floor, full_limit - gap, full_limit);
                        if full_limit <= floor {
                            assert_eq!(got, Next::Floor(floor));
                        } else {
                            assert_eq!(got, Next::Limit(full_limit), "step={step} floor={floor} gap={gap}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn good_core_needs_only_one_long_test() {
        assert_eq!(simulate(5, -30, -40, -40), (Next::Floor(-30), 6, 1));
    }

    #[test]
    fn lowering_the_floor_continues_a_capped_core() {
        let mut s = CoreSearch::default();
        s.passed(-30, Depth::Quick);
        s.passed(-30, Depth::Full);
        assert_eq!(s.next(5, -30), Next::Floor(-30));
        assert_eq!(s.next(5, -50), Next::Probe(-35, Depth::Quick));
    }

    #[test]
    fn crash_is_not_retried_at_the_same_level() {
        let mut s = CoreSearch::default();
        s.passed(-20, Depth::Quick);
        s.failed(-25, Depth::Quick);
        assert_eq!(s.next(5, -30), Next::Probe(-23, Depth::Quick));
    }
}

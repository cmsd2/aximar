//! Running a list of cells in a session of its own, for a client that keeps
//! its notebook itself and replays the cells a result depends on.
//!
//! Each call works in a session no other call uses at the same time, so no
//! state leaks between calls. A cache keeps the sessions of calls that
//! succeeded, keyed by the cells they ran. A call whose cells begin with a
//! kept session's cells takes that session out of the cache and runs only
//! the cells after them, so appending a cell to a list costs that cell.
//!
//! The runner doesn't know how a cell runs: a [`CellSession`] does. The MCP
//! server runs each cell as a client cell, with the cells before it as the
//! cells above, so labels follow the same rules as in the window.

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

/// A cell of a list: an ID unique in the list, and its Maxima code.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Cell {
    pub id: String,
    pub code: String,
}

/// Identifies a list of cells by each cell's ID and code, in order.
pub type PrefixKey = [u8; 32];

/// The keys of each prefix of `cells`: element `i` identifies the first
/// `i + 1` cells. Each key hashes the one before it with the next cell's
/// ID and code, so a list's keys extend its prefixes' keys.
pub fn prefix_keys(cells: &[Cell]) -> Vec<PrefixKey> {
    let mut key = PrefixKey::default();
    cells
        .iter()
        .map(|cell| {
            let mut hash = Sha256::new();
            hash.update(key);
            // Lengths first, so no two (ID, code) pairs give the same bytes
            for part in [&cell.id, &cell.code] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part.as_bytes());
            }
            key = hash.finalize().into();
            key
        })
        .collect()
}

/// Refuse a list the runner can't run: an empty one, or one with a
/// repeated cell ID.
pub fn check_cells(cells: &[Cell]) -> Result<(), String> {
    if cells.is_empty() {
        return Err("The list of cells is empty".to_string());
    }
    let mut seen = std::collections::HashSet::new();
    for cell in cells {
        if !seen.insert(cell.id.as_str()) {
            return Err(format!(
                "Cell ID '{}' appears more than once in the list",
                cell.id
            ));
        }
    }
    Ok(())
}

/// How one cell's run went.
#[derive(Debug, Clone, PartialEq)]
pub enum CellResult<T> {
    Ok(T),
    /// The cell failed. The runner stops the list and closes the session.
    Failed(T),
}

/// A session that runs cells, one at a time, in order.
pub trait CellSession: Send + Sized {
    /// What a session needs from its owner to run a cell. It stays with the
    /// owner, so cached sessions don't keep the owner alive.
    type Env: Sync;
    /// A cell's result
    type Output: Send;

    /// Whether the session can still run cells. The runner discards a
    /// cached session that can't, rather than run cells in a session that
    /// lost the earlier cells' state.
    fn alive(&self) -> bool;

    /// Run `cell`, with the IDs of the cells before it in the list.
    fn run_cell(
        &mut self,
        env: &Self::Env,
        cell: &Cell,
        above: &[String],
    ) -> impl Future<Output = CellResult<Self::Output>> + Send;

    /// Stop the session.
    fn close(self) -> impl Future<Output = ()> + Send;
}

/// The result of a list: the last cell's, or the first failing cell's.
#[derive(Debug, Clone, PartialEq)]
pub struct CellListOutcome<T> {
    /// The cell the output belongs to
    pub cell_id: String,
    pub output: T,
    /// Whether the cell failed, stopping the list there
    pub failed: bool,
    /// How many cells at the start of the list a cached session had already
    /// run, so this call didn't run them
    pub reused: usize,
}

/// Sessions that ran a list of cells, least recently used first.
struct SessionCache<S> {
    capacity: usize,
    entries: Vec<(PrefixKey, S)>,
}

impl<S> SessionCache<S> {
    /// Take out the session under the latest of `keys` that has one, with
    /// how many keys lead up to it (the cells it ran).
    fn take_longest(&mut self, keys: &[PrefixKey]) -> Option<(usize, S)> {
        keys.iter().enumerate().rev().find_map(|(i, key)| {
            let pos = self.entries.iter().position(|(k, _)| k == key)?;
            Some((i + 1, self.entries.remove(pos).1))
        })
    }

    /// Keep `session` under `key` as the most recently used, and return the
    /// sessions that no longer fit, for the caller to close.
    fn put(&mut self, key: PrefixKey, session: S) -> Vec<S> {
        let mut evicted = Vec::new();
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            evicted.push(self.entries.remove(pos).1);
        }
        self.entries.push((key, session));
        while self.entries.len() > self.capacity {
            evicted.push(self.entries.remove(0).1);
        }
        evicted
    }
}

/// Runs lists of cells, reusing the sessions of earlier lists that share a
/// prefix with them.
pub struct CellListRunner<S> {
    cache: Mutex<SessionCache<S>>,
    started: AtomicUsize,
}

impl<S: CellSession> CellListRunner<S> {
    /// A runner that keeps up to `capacity` sessions; 0 keeps none.
    pub fn new(capacity: usize) -> Self {
        CellListRunner {
            cache: Mutex::new(SessionCache {
                capacity,
                entries: Vec::new(),
            }),
            started: AtomicUsize::new(0),
        }
    }

    /// How many sessions the cache holds now.
    pub fn cached(&self) -> usize {
        self.cache.lock().unwrap().entries.len()
    }

    /// How many sessions this runner has started.
    pub fn sessions_started(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }

    /// Run `cells` in order, each with the cells before it as the cells
    /// above, and stop at the first that fails. The list must pass
    /// [`check_cells`]. A cached session that ran a prefix of the list runs
    /// only the rest; otherwise `start` gives a new session. After success
    /// the session goes back into the cache under the whole list; after a
    /// failure it closes.
    pub async fn run<F, Fut>(
        &self,
        env: &S::Env,
        cells: &[Cell],
        start: F,
    ) -> Result<CellListOutcome<S::Output>, String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<S, String>>,
    {
        check_cells(cells)?;
        let keys = prefix_keys(cells);
        let (last_key, prefixes) = keys.split_last().expect("checked: not empty");

        // Only a proper prefix will do: the last cell must run to give its
        // result, and running it again in a session that ran it would see
        // its own effects
        let taken = self.cache.lock().unwrap().take_longest(prefixes);
        let (reused, mut session) = match taken {
            Some((reused, session)) if session.alive() => (reused, session),
            taken => {
                if let Some((_, dead)) = taken {
                    dead.close().await;
                }
                self.started.fetch_add(1, Ordering::SeqCst);
                (0, start().await?)
            }
        };

        let ids: Vec<String> = cells.iter().map(|c| c.id.clone()).collect();
        let mut last = None;
        for (i, cell) in cells.iter().enumerate().skip(reused) {
            match session.run_cell(env, cell, &ids[..i]).await {
                CellResult::Ok(output) => last = Some((cell.id.clone(), output)),
                CellResult::Failed(output) => {
                    session.close().await;
                    return Ok(CellListOutcome {
                        cell_id: cell.id.clone(),
                        output,
                        failed: true,
                        reused,
                    });
                }
            }
        }

        let evicted = self.cache.lock().unwrap().put(*last_key, session);
        for old in evicted {
            old.close().await;
        }
        let (cell_id, output) = last.expect("a cached prefix leaves at least the last cell");
        Ok(CellListOutcome {
            cell_id,
            output,
            failed: false,
            reused,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex as StdMutex};

    use tokio::sync::Notify;

    use super::*;

    fn cells(list: &[(&str, &str)]) -> Vec<Cell> {
        list.iter()
            .map(|(id, code)| Cell {
                id: id.to_string(),
                code: code.to_string(),
            })
            .collect()
    }

    /// What fake sessions did: the cells each ran, and which closed.
    #[derive(Default)]
    struct Log {
        ran: Vec<(usize, String)>,
        closed: Vec<usize>,
    }

    /// Runs a cell by noting it. Code `fail` fails; code `wait` tells
    /// `entered` and waits for `gate`.
    struct Fake {
        n: usize,
        log: Arc<StdMutex<Log>>,
        alive: bool,
    }

    #[derive(Default)]
    struct Gates {
        entered: Notify,
        gate: Notify,
    }

    impl CellSession for Fake {
        type Env = Gates;
        /// (session number, cell ID)
        type Output = (usize, String);

        fn alive(&self) -> bool {
            self.alive
        }

        async fn run_cell(
            &mut self,
            env: &Gates,
            cell: &Cell,
            _above: &[String],
        ) -> CellResult<(usize, String)> {
            self.log.lock().unwrap().ran.push((self.n, cell.id.clone()));
            if cell.code == "wait" {
                env.entered.notify_one();
                env.gate.notified().await;
            }
            let output = (self.n, cell.id.clone());
            if cell.code == "fail" {
                CellResult::Failed(output)
            } else {
                CellResult::Ok(output)
            }
        }

        async fn close(self) {
            self.log.lock().unwrap().closed.push(self.n);
        }
    }

    struct Harness {
        runner: CellListRunner<Fake>,
        log: Arc<StdMutex<Log>>,
        gates: Gates,
    }

    impl Harness {
        fn new(capacity: usize) -> Self {
            Harness {
                runner: CellListRunner::new(capacity),
                log: Arc::default(),
                gates: Gates::default(),
            }
        }

        async fn run(&self, list: &[(&str, &str)]) -> CellListOutcome<(usize, String)> {
            let n = self.runner.sessions_started();
            let log = self.log.clone();
            self.runner
                .run(&self.gates, &cells(list), || async move {
                    Ok(Fake {
                        n,
                        log,
                        alive: true,
                    })
                })
                .await
                .unwrap()
        }

        fn ran(&self) -> Vec<(usize, String)> {
            std::mem::take(&mut self.log.lock().unwrap().ran)
        }

        fn closed(&self) -> Vec<usize> {
            self.log.lock().unwrap().closed.clone()
        }
    }

    fn ran(list: &[(usize, &str)]) -> Vec<(usize, String)> {
        list.iter().map(|(n, id)| (*n, id.to_string())).collect()
    }

    #[test]
    fn prefix_keys_differ_by_id() {
        let a = prefix_keys(&cells(&[("a", "1;"), ("b", "2;")]));
        let b = prefix_keys(&cells(&[("a", "1;"), ("c", "2;")]));
        assert_eq!(a[0], b[0]);
        assert_ne!(a[1], b[1]);
        // A list's keys extend its prefixes' keys
        assert_eq!(prefix_keys(&cells(&[("a", "1;")])), a[..1]);
        // Moving text between the ID and the code changes the key
        assert_ne!(
            prefix_keys(&cells(&[("ab", "c")])),
            prefix_keys(&cells(&[("a", "bc")]))
        );
    }

    #[test]
    fn empty_and_repeated_lists_are_refused() {
        assert!(check_cells(&[]).is_err());
        let err = check_cells(&cells(&[("a", "1;"), ("a", "2;")])).unwrap_err();
        assert!(err.contains("'a'"), "{err}");
        assert!(check_cells(&cells(&[("a", "1;"), ("b", "1;")])).is_ok());
    }

    #[tokio::test]
    async fn longest_prefix_wins() {
        let h = Harness::new(4);
        // A list with no proper prefix in the cache starts session 1
        h.run(&[("a", "1"), ("b", "2")]).await;
        h.run(&[("a", "1")]).await;
        h.ran();
        // Both sessions match a prefix; the one that ran a and b wins
        let out = h.run(&[("a", "1"), ("b", "2"), ("c", "3")]).await;
        assert_eq!(h.ran(), ran(&[(0, "c")]));
        assert_eq!((out.cell_id.as_str(), out.reused), ("c", 2));
        // The same list again: the session that ran all of it can't serve
        // it, so the one that ran only a does
        h.run(&[("a", "1"), ("b", "2"), ("c", "3")]).await;
        assert_eq!(h.ran(), ran(&[(1, "b"), (1, "c")]));
        // A list that differs in its first cell starts a session
        h.run(&[("a", "changed"), ("b", "2")]).await;
        assert_eq!(h.ran(), ran(&[(2, "a"), (2, "b")]));
    }

    #[tokio::test]
    async fn in_use_session_is_not_shared() {
        let h = Harness::new(4);
        h.run(&[("a", "1")]).await;
        h.ran();
        let (first, second) = tokio::join!(h.run(&[("a", "1"), ("w", "wait")]), async {
            // While the first call has session 0 out of the cache, a second
            // call with the same prefix gets a session of its own
            h.gates.entered.notified().await;
            let out = h.run(&[("a", "1"), ("b", "2")]).await;
            h.gates.gate.notify_one();
            out
        });
        assert_eq!((first.output.0, first.reused), (0, 1));
        assert_eq!((second.output.0, second.reused), (1, 0));
        assert_eq!(h.runner.sessions_started(), 2);
    }

    #[tokio::test]
    async fn lru_evicts_and_closes() {
        let h = Harness::new(2);
        h.run(&[("a", "1")]).await;
        h.run(&[("b", "1")]).await;
        // Using a's session makes b's the least recently used
        h.run(&[("a", "1"), ("a2", "2")]).await;
        h.run(&[("c", "1")]).await;
        assert_eq!(h.runner.cached(), 2);
        assert_eq!(h.closed(), vec![1]);
        // A third list evicts the least recently used again
        h.run(&[("d", "1")]).await;
        assert_eq!(h.closed(), vec![1, 0]);
    }

    #[tokio::test]
    async fn a_failing_cell_stops_the_list_and_closes_its_session() {
        let h = Harness::new(4);
        let out = h.run(&[("a", "fail"), ("b", "2")]).await;
        assert_eq!(
            (out.cell_id.as_str(), out.failed, h.ran()),
            ("a", true, ran(&[(0, "a")]))
        );
        assert_eq!((h.closed(), h.runner.cached()), (vec![0], 0));
    }

    #[tokio::test]
    async fn a_dead_cached_session_is_replaced() {
        let h = Harness::new(4);
        h.run(&[("a", "1")]).await;
        h.runner.cache.lock().unwrap().entries[0].1.alive = false;
        let out = h.run(&[("a", "1"), ("b", "2")]).await;
        assert_eq!(out.reused, 0);
        assert_eq!(h.closed(), vec![0]);
    }

    #[tokio::test]
    async fn size_zero_keeps_no_sessions() {
        let h = Harness::new(0);
        h.run(&[("a", "1")]).await;
        let out = h.run(&[("a", "1"), ("b", "2")]).await;
        assert_eq!((out.reused, h.runner.cached()), (0, 0));
        assert_eq!(h.closed(), vec![0, 1]);
    }
}

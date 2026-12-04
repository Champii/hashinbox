# 107: Locks and notify in dsql, the queue on top, roles in main

Status: proposed (doc only). Order of work: dsql listen and the notification model, dsql locks, the tasks store
contract, the SQLite store, shared state on notify, roles, the Postgres store.

## Goals

- One interface in `dsql` for listen/notify, the same on SQLite and Postgres.
- One interface in `dsql` for locks, the same on both; the queue needs no
  `SELECT ... FOR UPDATE`.
- The queue (`packages/tasks`) states what it needs from a store, uses notify to wake,
  and leaves locks to the store.
- `MemoryStore` stays as the reference: it documents each rule; every store passes the
  same conformance suite.
- `main` composes roles (`--api`, `--workers N`), so the API and the workers run and
  scale apart.
- Clear concepts, numbered rules, examples, more tests.

## Today

- Wake-up is in-process only: `Notifying` (`packages/tasks/src/storage.rs:153`) signals
  a `watch` after each write; a 1 s tick (`apps/server/src/main.rs`, `TICK`) catches the
  rest. Another process never hears it.
- A claimed job holds a lease: `run_at` becomes the lease end, timeout + 5 s
  (`packages/tasks/src/executor.rs:80`, `GRACE`). A dead process's jobs come back only
  when the lease runs out.
- Conflicts are a prefix rule on dotted topics (`packages/tasks/src/topic.rs`), run in SQL by two
  Rust functions, `CONFLICTS` and `BLOCKS` (`apps/server/src/db.rs:83`), in the claim
  query (`apps/server/src/models/task.rs:198`).
- Claims are safe because SQLite runs one writer at a time (`BEGIN IMMEDIATE`,
  `packages/dsql/src/tx.rs:15`). On Postgres the same code would race.
- `unique` is read-then-insert in one transaction (`usecase/tasks.rs`, `enqueue`).
- `main.rs` builds everything in one process: API, executor, all five workers.
- In-process state the API and workers share: the candle cache
  (`models/market_candle_1h.rs:210`), the node container (enabled/disabled nodes), the
  log feed (`usecase/logs.rs:68`).

## Concepts

- Notification: a row in the application's `notification` table, on a named channel. A
  wake-up hint, never data.
- `dsql::listen`: wakes on a change (Postgres `LISTEN`, SQLite `data_version`) and runs
  the caller's read. One listener per process; it fans rows out to subscribers.
- Key lock: held for one write transaction (`Tx`). Ends on commit, rollback or
  disconnect. Makes a piece of code take turns; locks no row.
- Process lock: held until dropped, or until the process dies. The queue holds one per
  running job (job lock): free means the run is gone.
- Role: what a process runs: the API, N concurrent workers, or both.

## Notify: the `notification` model, and `dsql::listen`

Split by owner:
- The application owns the data: a `notification` table and its model
  (`apps/server/src/models/notification.rs`). Broadcasting is an insert into it.
- dsql owns only the wake-up: `dsql::listen`, one interface over Postgres `LISTEN` and
  SQLite `PRAGMA data_version`. dsql knows no table.

The model:

```sql
-- SQLite (init.sql)                          -- Postgres (migration)
CREATE TABLE notification (                   CREATE TABLE notification (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,    id      bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    channel TEXT    NOT NULL,                     channel text   NOT NULL,
    payload TEXT    NOT NULL,                     payload text   NOT NULL,
    at      INTEGER NOT NULL -- ms                at      bigint NOT NULL -- ms
);                                            );
```

```rust
// models/notification.rs
pub struct Notification { pub id: i64, pub channel: String, pub payload: String, pub at: i64 }
pub mod db {
    /// Broadcasts: seen on commit, never on rollback.
    pub async fn insert(conn: &mut Conn, channel: &str, payload: &str) -> QueryResult<i64>;
    /// After `last`, oldest first.
    pub async fn find_after(conn: &mut Conn, last: i64, limit: i64) -> QueryResult<Vec<Notification>>;
    pub async fn last_id(conn: &mut Conn) -> QueryResult<i64>;
}
```

- Ids only grow (`AUTOINCREMENT`, identity), so "after `last`" is well defined.
- Size limit, not time: a trigger on insert, every 100th id,
  `DELETE FROM notification WHERE id <= NEW.id - 10000`. Plain SQL, the same on both;
  it holds with no listener running.
- Postgres also gets a statement trigger on the table: `pg_notify('notification', '')`,
  sent on commit, once per transaction (Postgres folds identical notifications).
- Channel: `[a-z0-9_.]`, 1-63 chars. Payload: at most 1 KiB, JSON or an id.

dsql:

```rust
/// Calls `read` on the listener's own connection now and after every change, and yields
/// what it returns. Postgres: `LISTEN channel`. SQLite: `PRAGMA data_version` polled
/// every `interval`; `channel` is unused (any commit is a change).
pub async fn listen<T, F>(config: &Config, channel: &str, read: F) -> error::Result<Listen<T>>
where
    T: Send + 'static,
    F: for<'c> FnMut(&'c mut Conn) -> BoxFuture<'c, QueryResult<Vec<T>>> + Send + 'static;

pub enum Event<T> {
    Changed(Vec<T>), // what `read` returned
    Reset,           // the connection was lost and remade: changes may have been missed
}
impl<T> Listen<T> {
    pub async fn recv(&mut self) -> Event<T>;
}
```

- Its own connection, never from the pool. It runs `read` on that connection.
- Postgres: waits on `notifications_stream()` (diesel-async 0.9.2, `src/pg/mod.rs:762`).
  The notification carries nothing; `read` fetches.
- SQLite: `data_version` changes when another connection commits, in this process or
  another one on the host. Honker measures 2-3 µs a check (`honker-core/src/lib.rs`,
  `run_poll_loop`). Interval 10 ms by default.
- A lost connection: dsql reconnects and yields `Reset`.

The application's listener, one per process, in the model:

```rust
let mut last = notification::db::last_id(&mut conn).await?;  // no history
let mut listen = dsql::listen(&config, "notification", move |conn| {
    Box::pin(async move { notification::db::find_after(conn, last, 1000).await })
}).await?;
// Changed(rows): fan out by channel, move `last`; a gap after `last` (pruned): Reset to all.
// Reset: every subscriber re-reads its state.
```

- Every subscriber treats a notification as a hint and re-reads; on `Reset` it re-reads
  everything.
- Rejected:
  - `pg_notify` payloads as the message: lost when nobody listens, 8000 bytes, and a
    second read path next to SQLite's.
  - Honker's kernel file events: can miss events, no cross-check.
  - Honker's `-shm` reads: trust SQLite's file layout, stop silently on change, and
    still poll at 1 ms.

## dsql: locks

Two primitives, each with one meaning on both backends:
- a key lock, for the rest of one write transaction: makes a piece of code take turns;
- a process lock, until dropped or until the process dies: says a piece of work is
  still alive.

The queue needs no `SELECT ... FOR UPDATE`: claims take turns, `status` marks what is
taken, job locks say whether the run behind a `status = 1` row still exists.
`for_update` is added later, with the Postgres store, if real read-then-write code needs
it; on SQLite it would do nothing.

1. `Tx`: the only way to write.
   ```rust
   pub async fn begin<T, E, F>(conn: &mut Conn, f: F) -> Result<T, E>
   where F: AsyncFnOnce(&mut Tx) -> Result<T, E>;
   ```
   - SQLite: `BEGIN IMMEDIATE`. The write lock is taken at `BEGIN`, before any read. A
     second writer, in this process or another on the host, waits at its `BEGIN`
     (`busy_timeout`); its reads then see the first one's commit.
   - Postgres: `BEGIN`, read committed. Each statement sees what was committed before
     it started, so a statement after a key lock sees the previous holder's commit.
   - A `DEFERRED` SQLite transaction breaks this: two writers read the same rows, the
     second fails with `SQLITE_BUSY_SNAPSHOT`, and `busy_timeout` cannot help.
2. Key lock: `dsql::lock(tx, key)`, until the transaction ends. Waits while another
   transaction holds it.
   - Postgres: `pg_advisory_xact_lock($1)`. Safe on pooled connections.
   - SQLite: nothing to do. Only one write transaction runs in the whole database, so
     the caller is already alone.
   - Accepts only `&mut Tx`: a key lock outside a write transaction does not compile.
   - It locks no row. It protects a piece of code that every caller runs under the same
     key, such as the queue's claim.
3. `Key`: an `i64` made in Rust. `Key::of("tasks.claim")` (the first 8 bytes of its
   SHA-256) or `Key::job(id)`. The same number on both backends, never Postgres' internal
   `hashtextextended`.
4. `Locks`: process locks, one `Locks` per process.
   ```rust
   impl Locks {
       pub async fn open(config: &Config) -> error::Result<Self>;
       /// The lock on `key`, or `None` when it is held: by another process, or already
       /// by this one. Never waits.
       pub async fn try_lock(&self, key: Key) -> error::Result<Option<Guard>>;
       /// Fires when every lock this process held is gone (Postgres: lost connection).
       pub fn lost(&self) -> watch::Receiver<bool>;
   }
   // Guard: Drop releases.
   ```
   - In-process registry first: a key this process holds answers `None` without asking
     the backend. Both backends would answer "free" for our own key: POSIX locks belong
     to the process, Postgres advisory locks are re-entrant on a connection.
   - SQLite:
     - one file `<db>.lock`, derived from the configured database path
       (`.data/hashinbox.db` gives `.data/hashinbox.db.lock`), never hardcoded;
     - opened once and never closed while the process runs; nothing else opens it
       (closing any descriptor drops the process's POSIX locks on it);
     - one byte per key, at offset `key & (2^63 - 1)`;
     - Unix: `fcntl` `F_SETLK`, `F_WRLCK`, length 1; held elsewhere: `EAGAIN`, so `None`.
       Windows: `LockFileEx` with `LOCKFILE_FAIL_IMMEDIATELY`;
     - local disk only. It works across containers that share the mount.
   - Postgres:
     - a dedicated connection, never from the pool;
     - `pg_try_advisory_lock($1)` (`false`: held elsewhere, so `None`) and
       `pg_advisory_unlock($1)`;
     - if that connection drops, every lock is gone: `lost()` fires, and holders stop.
   - No list of held locks on either backend, and none needed: the list of things to
     check comes from a table, the answer for each from `try_lock`.

How a process lock ends when its process dies:

| Event | SQLite | Postgres |
|---|---|---|
| crash or kill on the host | at once: the kernel drops the process's locks | at once: the socket closes, the backend exits |
| power loss | gone after reboot (locks live in kernel memory) | after TCP keepalive: set it short (10 s idle, 5 s interval, 3 probes) |
| network cut | not possible: one host | after keepalive; the worker sees `lost()` and stops |
| process frozen | still held: the run timeout | still held: the run timeout |

- Windows frees a dead process's locks too, but its docs say the release may be delayed.


## tasks: what the workers rely on

| Need | Who | Today |
|---|---|---|
| durable jobs, survive restarts | all | `q` table |
| saved progress, fenced writes, in the caller's transaction | broadcast (`record`, `broadcast.rs:335`) | `task::db::update` with `attempt` |
| run later, recurring (`Again`), retry with backoff, timeout, deadline | all | `run_at`, `Ack`, `Policy` |
| concurrency per kind | index 4, broadcast 4, triggers 2, market 1, prune 1 | `Policy.concurrency` |
| one unfinished job per kind and topic | index, triggers, market, prune | `unique`, read then insert |
| nothing more to do (`Idle`); woken by a new enqueue | index (no node), triggers | `Ack::Idle`, `networks.rs:485` |
| in line per sender (`Wait`) | broadcast, scope `chain:network`, key sender | prefix topics, `BLOCKS` |
| a round gives way to its network's jobs (`Skip`) | triggers `chain:network` | `OnLock::Skip` |
| recurring jobs exist once (`before`) | index, market, prune | `Worker::before`, `unique` |
| history for the UI, pruned | Jobs page, `trigger_run_with_jobs` | finished rows, `prune` |

## tasks: the store contract

```rust
#[async_trait]
pub trait Store: Send + Sync {
    /// Stores `job` as the next id; with `unique`, answers the unfinished job of its
    /// kind, scope and key instead.
    async fn enqueue(&self, job: Job, unique: bool) -> Result<Admission, StoreError>;
    /// Frees orphans, then takes up to `limit` due jobs of any kind, oldest first,
    /// within each kind's free slots: job lock taken, `status = 1`, `attempts + 1`.
    async fn claim(&self, claim: Claim<'_>) -> Result<Vec<Claimed>, StoreError>;
    /// Writes `job` only while it runs `attempt`; `Stale` otherwise.
    async fn update(&self, job: Job, attempt: u32) -> Result<(), StoreError>;
    async fn get(&self, id: Id) -> Result<Option<Job>, StoreError>;
    /// When to look again: a store notification, or `Reset`.
    fn changes(&self) -> Changes;
}
pub struct Claim<'a> { limit: usize, now: u64, kinds: &'a [Slots] }
pub struct Slots { kind: &'static str, free: usize, on_lock: OnLock, crashes: Option<u32> }
pub struct Claimed { job: Job, guard: Guard } // the executor holds the guard for the run
```

- The store owns locks; the queue trigger owns notify. Workers never see either.
- `Claim.until` goes: no lease. `run_at` means "not before" only.
- `Notifying` goes. The queue trigger, plain SQL on both backends:
  ```sql
  -- AFTER INSERT ON q, and AFTER UPDATE OF status, run_at ON q
  INSERT INTO notification (channel, payload, at) VALUES ('tasks', NEW.kind, :now_ms);
  ```
  SQLite: a trigger body. Postgres: a trigger function. No Rust function, so any writer
  (the `sqlite3` CLI, `psql`, a migration) wakes the workers.
- `MemoryStore`: one process; "death" of a run is dropping its guard; `changes` is an
  in-process `watch`.

The claim, the same code on both backends, in one transaction:

```rust
dsql::begin(&mut conn, async |tx| {
    dsql::lock(tx, Key::of("tasks.claim")).await?;           // 1. take your turn
    for id in task::db::running(tx).await? {                  // 2. free orphans: status = 1
        if let Some(guard) = locks.try_lock(Key::job(id)).await? {
            drop(guard);                                       //    nobody runs it
            task::db::free(tx, id).await?;                     //    status = 0
        }
    }
    let due = task::db::due(tx, now, limit).await?;            // 3. (job, blocker), in line order
    let mut claimed = Vec::new();
    for (job, blocker) in due {                                // 4. pick within free slots
        // blocker: Wait leaves it pending; Skip finishes it `skipped`, naming the blocker
        let Some(guard) = locks.try_lock(Key::job(job.id)).await? else { continue };
        task::db::take(tx, &job).await?;                       //    status = 1, attempts + 1
        claimed.push(Claimed { job, guard });                  //    lock before commit
    }
    Ok(claimed)
}).await?
```

- Step 1: claims take turns. SQLite is already alone at `BEGIN`; Postgres waits on the
  key. Nothing else ever locks a row for the queue.
- Step 2: the list of claimed jobs comes from `q`; whether each still runs comes from
  its job lock. Our own runs answer `None` (registry). A crashed process's runs, a
  panicked or dropped run inside a live process: all answer `Some`, and are freed.
- Step 4: the job lock is taken before the commit. Claims take turns, so no claimer ever
  sees a committed `status = 1` row whose lock is not yet held.
- A claim runs on process start, on a notification, and on the executor's timer (the
  next `run_at`, at most 1 s idle). A crash sends no notification; the timer covers it.
- Fencing: every write of a run checks `status = 1 AND attempts = :a`. A freed and
  re-claimed job has a higher `attempts`, so the old run's writes get `Stale`.
- A crash counts: `attempts + 1` is written at claim. Past `crashes`: failed `crashed`.

How each rule holds:

| Rule | MemoryStore | SQLite and Postgres stores |
|---|---|---|
| no job claimed twice | one mutex | claims take turns (`Tx` + `dsql::lock`); taken jobs are `status = 1` |
| a dead run's job comes back at once | guard dropped | step 2: its job lock is free |
| a stuck run does not leak | executor timeout drops the guard | the same |
| a crash counts as an attempt | `attempts + 1` at claim | the same; past `crashes`: failed `crashed` |
| unique | a scan | partial unique index; `INSERT ... ON CONFLICT DO NOTHING` |
| Wait and Skip, by scope and key | `Job::blocks` | plain SQL below; no Rust SQL functions |
| fenced writes | attempt check | `WHERE id AND status = 1 AND attempts = :a` |
| wake | `watch` | the queue trigger inserts into `notification` |
| lost process locks (Postgres) | - | `Locks::lost` stops every run; their jobs are freed by the next claim |

Topics: a `scope` and an optional `key`, two columns instead of a dotted path of any
depth. All five workers use two levels at most:

| Job | `scope` | `key` |
|---|---|---|
| broadcast | `ethereum:sepolia` | sender address |
| trigger round | `ethereum:sepolia` | NULL: the whole network |
| index | `index:ethereum:sepolia` | NULL |
| market | `market` | NULL |
| prune | `prune` | NULL |

```rust
// packages/tasks: replaces the dotted `Topic` and its prefix rule
pub struct Topic { pub scope: String, pub key: Option<String> }
impl Topic {
    /// Same scope, and either covers the whole scope or both have the same key.
    pub fn conflicts(&self, other: &Self) -> bool {
        self.scope == other.scope
            && (self.key.is_none() || other.key.is_none() || self.key == other.key)
    }
}
```

The conflict rule, in portable SQL. Topics need no locks: under the claim turn every
unfinished job is in `q`, and step 2 already freed the orphans. `CONFLICTS` and `BLOCKS`
go away:

```sql
EXISTS (SELECT 1 FROM q other
        WHERE other.scope = job.scope                                      -- conflicts
          AND (other.key IS NULL OR job.key IS NULL OR other.key = job.key)
          AND other.id <> job.id                                           -- and blocks:
          AND (other.status = 1                                            --   runs, or
               OR (other.status = 0 AND other.id < job.id                  --   ahead in line
                   AND (other.run_at <= :now OR other.attempts > 0))))     --   holding its place
```

- Equality on `scope`, so an index serves it. No `substr`, no `LIKE`, no prefixes.
- The queries are written in diesel's DSL, with `alias!` for the self-join, so the
  placeholders are diesel's on both backends.
- `MemoryStore` keeps the same rule in Rust (`Topic::conflicts`, `Job::blocks`). The
  conformance suite keeps the two equal.
- Rejected: topic locks (shared on the scope, exclusive on the key). Locks know what
  runs, not who is ahead in line, so the SQL is needed anyway.

Schema change to `q` (the `topic` column goes):

```sql
ALTER TABLE q ADD COLUMN scope  TEXT    NOT NULL;
ALTER TABLE q ADD COLUMN key    TEXT;               -- NULL: the whole scope
ALTER TABLE q ADD COLUMN single INTEGER NOT NULL;   -- 1 when the kind is unique
CREATE INDEX q_scope ON q (scope) WHERE status IN (0, 1);
CREATE UNIQUE INDEX q_single ON q (kind, scope, COALESCE(key, ''))
    WHERE single = 1 AND status IN (0, 1);
```

- `INSERT ... ON CONFLICT DO NOTHING` answers the unfinished job instead.
- Postgres: `single boolean`, `WHERE single AND ...`; the rest is the same.
- No `owner` column: the job lock is the owner.


## Roles: composing main

```
hashinbox serve                    # = --api --workers 8: today
hashinbox serve --api              # API only, no executor
hashinbox serve --workers 8        # 8 concurrent runs, no API
hashinbox serve --api --workers 8
```

- `--workers N`: N runs at once in this process. Every worker runs every kind; no kind
  or topic filter.
- `Policy.concurrency` stays as a cap per kind inside the N slots, so one kind cannot
  take them all (index of many networks would otherwise starve broadcast).
- Each process: db pool, one `dsql::listen`, `Locks`, config.
- API role:
  - also needs nodes (balances, sends, node probes) and the store to `enqueue` and `get`;
  - runs migrations and bootstrap.
- Worker role:
  - also needs nodes, chains and the market HTTP clients;
  - an executor with N slots and every worker.
- State that must move onto notify when the roles split:
  - candle cache: market writes, the API reads. Channel `market`: reload;
  - node container: the API enables or disables a node; a worker auto-disables one.
    Channel `networks`: reload that network;
  - log feed: rows land in the DB; the SSE feed reads rows after `logs`, not the process's
    own events.
- Scale:
  - SQLite: several processes on one host only (file locks, WAL);
  - Postgres: any number of hosts.
- Migrations:
  - run under `dsql::lock(tx, Key::of("migrate"))`, so two starting processes do not race;
  - SQLite already runs them one at a time.

## Rules

1. A notification is a hint. A consumer re-reads state. On `Reset` it re-reads
   everything.
2. Notify inside the transaction that made the change, never after it. Broadcasting is
   an insert into the notification table; the queue does it by trigger.
3. One `dsql::listen` and one `Locks` per process, each on its own connection or file.
4. Locks are taken in Rust only, never by a function inside SQL.
5. Writes happen only in `dsql::begin` (`Tx`). Code that every caller must run one at a
   time takes `dsql::lock(tx, key)` first.
6. No connection is held across node, SDK or slow calls. Process locks never need one.
7. The queue's store owns locks, its trigger owns notify. Workers and the executor own
   neither.
8. A claimed job is `status = 1` and has its job lock, taken before the commit. A free
   job lock on a `status = 1` row means its run is gone: the next claim frees it.
9. Every write of a run is fenced by `attempts`.
10. Topics are decided in SQL under the claim turn, never by locks.
11. Every store passes `tasks::store_contract!`. `MemoryStore` is the reference.

## Examples

```rust
// enqueue from the API: the trigger inserts the wake, it rides on the commit
let id = task::db::insert(&mut conn, &row, now).await?;

// any other broadcast: an insert, in the transaction that made the change
dsql::begin(&mut conn, async |tx| {
    node::db::disable(tx, &id).await?;
    notification::db::insert(tx, "nodes", &id).await?;
    Ok::<_, error::Error>(())
}).await?;

// the claim: see the store contract

// the executor waits for a change, a timer, or a run to end
select! { _ = changes.recv() => {}, _ = sleep_until(next_due) => {}, Some(_) = running.join_next() => {} }

// a run holds its guard; any way it ends drops the guard
running.spawn(async move { let _guard = claimed.guard; worker.run(claimed.job).await });
```

## Tests to add

- dsql listen and the notification model, both backends:
  - commit delivers, rollback does not;
  - order kept per channel;
  - two pools on one SQLite file deliver to each other (another process);
  - a lagging subscriber gets `Reset`;
  - a restarted listener gets `Reset` and no history;
  - the table never holds more than `keep` + 100 rows;
  - rows pruned past a slow listener's `last` give it `Reset`;
  - an insert into `q` from plain SQL wakes the queue.
- dsql locks:
  - `try_lock` on a key this process holds is `None`;
  - a child process holds a key: `try_lock` is `None`; kill -9 the child: `try_lock`
    succeeds at once;
  - two processes claim at once on one SQLite file: the second waits at `BEGIN` and
    takes the next job;
  - `dsql::lock` serializes two transactions on Postgres;
  - `dsql::lock` outside `Tx` does not compile (a compile-fail test).
- tasks contract, new cases:
  - kill -9 a worker process: its jobs are claimed again by the other at the next claim;
  - a panicked run in a live process: its job is claimed again;
  - a live run's job is never freed;
  - crashes past `crashes` fail the job `crashed`;
  - a freed job's old run writes `Stale`;
  - `unique` under two concurrent enqueues keeps one;
  - two processes never run conflicting jobs together;
  - a kind at its cap leaves slots to the others;
  - a notify wakes another process's queue in under 50 ms.
- Roles:
  - `--api` runs no executor;
  - `--workers 2` runs at most 2 at once;
  - an API enqueue wakes a worker process.

## Steps

1. `dsql::listen`; the `notification` model, table and size trigger; tests.
2. `Tx`, `dsql::lock`, `Key`, `Locks`, tests.
3. tasks:
   - the contract: job locks, no lease, claim of any kind within slots, `changes` on the
     store, `crashes`;
   - `MemoryStore` updated;
   - the suite extended.
4. SQLite store:
   - job locks in the claim;
   - `scope`, `key`, `single` columns instead of `topic`;
   - plain conflict SQL;
   - drop `CONFLICTS` and `BLOCKS`;
   - the queue trigger on `q`;
   - drop `Notifying`.
5. Shared state onto notify: candles, the node container, the log feed.
6. Roles in `config.rs` and `main.rs`: `--api`, `--workers N`.
7. Postgres store: the same queries; runs the same suite, in CI with a Postgres service.

## Open questions

1. Crash cap: should broadcast set `crashes: None` (a recorded payment is never failed by
   the queue, only logged on each reclaim)? Others default to `retry.attempts`?
2. SQLite listener interval: 10 ms default, or Honker's 1 ms?
3. Migrations in a split deployment: the API role, or a separate `hashinbox migrate`?
4. Default for `--workers` when only `serve` is given: 8?
5. Does a worker-only process serve `/health` on a port of its own?

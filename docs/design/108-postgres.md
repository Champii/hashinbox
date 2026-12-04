# 108: Postgres

Status: proposed (doc only). How the server gets to run on Postgres as well as SQLite.

Decided:
- The backend is picked when building: the `pg` feature, two binaries. No `MultiConnection`.
- 107 (queue, notify, locks, the `notification` model, `scope` + `key`) is one step of
  this plan.
- `CONFLICTS` and `BLOCKS` go with 107.

## Goals

- No hand-written SQL in models. Every query is diesel DSL over a `table!`: a table or a
  view.
- Backend differences live in the two schema files, not in Rust.
- Every list query stays index-backed on both backends, checked by a test.
- One test suite, run on both backends in CI.

## Today

- 28 `sql_query` calls in `apps/server/src` (27 in models, 1 in a test of `db.rs`). All
  use SQLite placeholders (`?1`, `?`); Postgres needs `$1`. None runs on Postgres.
- 14 raw fragments (`dsl::sql::<..>(..)`) inside DSL queries; 6 of them SQLite-only.
- `apps/server/init.sql`: 845 lines, SQLite only: 4 views, 1 trigger, `AUTOINCREMENT`,
  `WITHOUT ROWID`, `IIF`, scalar `MAX(a, b)`, `json_*`, `GLOB`, `strftime`,
  `INSERT OR IGNORE`. `seed.sql` (107 lines) is plain inserts.
- Three views already have a `table!` (`models/schema.rs:131` `transaction_with_legs`,
  `:150` `wallet_index_with_balance`, `:211` `network_state`).
- `SUM_DECIMAL` is in use: the `wallet_index_with_balance` view calls it
  (`init.sql:324`, `:344`). The server registers its own copy (`db.rs:24`, `:53`); dsql
  already has one with a Postgres aggregate (`packages/dsql/src/decimal.rs:19`,
  `PG_SUM_DECIMAL` at `:24`). It stays; the server's copy goes, dsql's is used.
- `apps/server` has no `pg` feature. CI runs clippy on `dsql --features pg` only
  (`.github/workflows/ci.yml:37`).
- The database is a path (`config.rs:59`, `--db`, default `.data/hashinbox.db`). A new
  file gets `init.sql` and `seed.sql` once (`db.rs:178`). No migrations.

## Rules

1. Models use diesel DSL only. No `sql_query`, no `dsl::sql` fragments.
2. A query too big for DSL becomes a view, written per backend in the schema files, with a
   `table!` over it. Rust reads it with DSL.
3. `dsql::choose`, `dsql::sqlite!` and `dsql::pg!` appear only in `dsql` and `db.rs`.
4. SQL builds no JSON, except the `network_state` view. JSON columns are read whole and
   parsed in Rust (`dsql::Json`). SQL looks inside JSON only in the places listed under
   JSON.
5. The portable subset, on both backends:
   - `CASE`, not `IIF`; `CASE`, not scalar `MIN(a, b)` / `MAX(a, b)`;
   - `ON CONFLICT`, not `INSERT OR`;
   - no arithmetic on booleans (`SUM(enabled)`): count with `CASE`;
   - no null-safe `IS` between columns: make the columns `NOT NULL`, or test `IS NULL`;
   - times come from Rust as Unix ms, never from `now()` or `strftime`;
   - order on a nullable column only through a non-null key (`COALESCE`), since NULL
     sorts first in SQLite and last in Postgres.
6. Every list query has an EXPLAIN test on both backends (see Tests).
7. Text order is byte order on both: the Postgres database uses the `C` collation.

## Raw queries: verdicts

Verdicts: DSL (diesel's query builder), view (a view per backend plus `table!`),
per-backend (`dsql::choose`), delete.

Transactions (`models/transaction.rs`). All four read `transaction_with_legs`, which builds
each row's legs as JSON (`init.sql:177`). That view goes (see Views); each read becomes
two DSL queries: the page of `"transaction"` rows, then their legs by `leg_transaction`.

| Where | What | SQLite-only | Verdict |
|---|---|---|---|
| `:510` `find_page` | network's transactions, keyset on 4 `COALESCE` keys | `?N`, the view's JSON | DSL, two queries; expression index |
| `:554` `find_pending_page` | mempool page | `?N`, the view's JSON | DSL, two queries; partial index |
| `:587` `find_by_block_page` | a block's transactions | `?N`, the view's JSON | DSL, two queries |
| `:613` `find_sent_by` | pending ones a sender pays from (`EXISTS` on leg) | `?N`, the view's JSON | DSL (`exists`), two queries |

Legs (`models/leg.rs`).

| Where | What | SQLite-only | Verdict |
|---|---|---|---|
| `:550` `find_page` | an index's mined legs with txid and block time | `?N`, row-value compare | DSL, two left joins, `dsql::before` |
| `:606` `find_running` | each index's highest seq and last totals at a position | `json_each(?1)` | DSL: one `group_by` + `max(seq)` over `eq_any(ids)`, one ordered `first` per index |
| `:758` `archive` | archive unspent coins, `RETURNING amount` | `?N` | DSL: `update` + `not(exists(..))` over `alias!(leg as s)` + `returning` |
| `:893` `find_unspent` | unspent coins of addresses | `json_each(?3)` | DSL: `address.eq_any(..)`, two `not(exists(..))` over aliases |

Wallets (`models/wallet.rs`).

| Where | What | SQLite-only | Verdict |
|---|---|---|---|
| `:328` `get` | wallet with its indexes as one JSON object | `json_group_object`, `json_object`, `json(iif(..))` | DSL, two queries: the wallet, then `wallet_index_with_balance` by `wallet_id`; grouped in Rust |
| `:386` `find_page` | the same for a page | the same | DSL, two queries, `wallet_id.eq_any(page ids)` |
| `:443` `insert` | insert, nothing when kept | `?N` | DSL: `insert_into(..).on_conflict_do_nothing()` |
| `:470` | a kept watch-only row takes a key | `?N` | DSL: `update` with filters |
| `:486` | a kept row takes an external id | `?N` | DSL: `update` with filters |
| `:552` `find_tags_page` | distinct tags, keyset | `json_each(w.tags)` | DSL over a new `wallet_tag` view |

Wallet indexes (`models/wallet_index.rs`).

| Where | What | SQLite-only | Verdict |
|---|---|---|---|
| `:341` `get_at_tip` | one row of the balance view | `?N` | DSL: `wallet_index_with_balance::table.find(id)` |
| `:455` held with a pending balance | indexes in a list, keyed, balance due | `json_each`, `->>` | DSL: ids made in Rust (`{chain}.{network}.{address}.{asset}`), `id.eq_any(..)` |
| `:549` `get_next` | lowest next position in bounds | `?N`, subquery | DSL: `min(coalesce(indexed_at + 1, birthday))`, filters on the same expression |
| `:586` `advance` | move indexes onto a block, `RETURNING id` | `?N` | DSL: `update` + `wallet_id.eq_any(subquery)` + `returning` |
| `:779` `cap_indexed_at` | cap `indexed_at` after a reorg | `IIF` | DSL: `case_when` |
| `:939` `read` | a selector over the balance view | `?`, SQL text built from `Selector` | DSL: `into_boxed()`, the selector compiled to a boxed expression |

Others.

| Where | What | SQLite-only | Verdict |
|---|---|---|---|
| `network_index.rs:101` `upsert` | insert or move tip, confirmed, counters | `IIF`, `IS NOT`, `?N` | DSL: `on_conflict(..).do_update()` with `excluded` and `case_when`; `tip` is `NOT NULL`, so `<>` |
| `log.rs:316` per job | keep each job's newest N | `?`, `MATERIALIZED`, `OFFSET` in a subquery | DSL loop: jobs over N (`group_by` + `having`), then per job one cut id and one `delete` |
| `log.rs:341` per network | the same per network, jobless | `IS` on nullable columns | DSL loop as above; NULL network is its own branch (`is_null`) |
| `task.rs:212` `due` | due jobs and their blocker | `CONFLICTS`, `BLOCKS` | DSL with `alias!`, per 107 (`scope` + `key`) |
| `trigger_run.rs:172` runs page | runs with their jobs | view over `json_each(run.jobs)` | DSL, two queries: the runs page, then `q` by the ids in `jobs`. The view goes |
| `block.rs:470` `delete_unused_below` | prune blocks nothing needs | `?N` | DSL: `delete` + `max` subquery + two `not(exists(..))` |
| `market_quote.rs:45`, `:52` | market and its newest candle time | `?1` | DSL: `select(.., subquery.single_value())` |
| `db.rs:216` | test of the server's `SUM_DECIMAL` | `json_each` | delete, with the server's copy; dsql tests its own |

Raw fragments inside DSL queries.

| Where | What | Verdict |
|---|---|---|
| `transaction.rs:469` `count` | `SUM(block IS NOT NULL AND state = 2)` | DSL: `sum(case_when(..))` |
| `trigger.rs:250` `count` | `SUM(enabled)`: a boolean sum, fails on Postgres | DSL: `sum(case_when(enabled, 1))` |
| `task.rs:342`, `:346` | job network by `json_extract(input, ..)` | DSL: `scope.eq_any([c:n, index:c:n])` (107) |
| `task.rs:359` | `(updated_at, id) < (..)` | `dsql::before` |
| `wallet.rs:571` `count_tags` | `SUM(json_array_length(tags))` | DSL: `count` over `wallet_tag` |
| `wallet_index.rs:484` | `COUNT(DISTINCT wallet_id)` | DSL: `count_distinct` |
| `wallet_index.rs:530`, `:532` | `COALESCE(indexed_at + 1, birthday)` | DSL: `coalesce` (below) |
| `wallet_index.rs:717` | scalar `MIN(birthday, ?)` | DSL: `case_when(birthday.gt(below), below).otherwise(birthday)` |
| `*.rs` `count_by_hour` x4 (`transaction.rs:487`, `trigger_run.rs:119`, `task.rs:317`, `block.rs:406`) | `(ts - since) / 3600 AS hour`, grouped by alias | DSL arithmetic; if diesel's grouping check refuses the expression, the fragment stays: it is the same text on both |

Counts: DSL 27 queries (two of them via 107), view 1 new (`wallet_tag`), per-backend 0,
delete 1. Fragments: 14, all to DSL except possibly the 4 `count_by_hour`.

Helpers dsql gains for this, each one portable:

```rust
diesel::define_sql_function! { fn coalesce<T: SingleValue>(a: Nullable<T>, b: T) -> T; }

// a row-value keyset compare, any arity up to 4: renders `(a, b, c) < ($1, $2, $3)`.
// Today's `after` / `before` (page.rs:183, :202) expand to `a < x OR (a = x AND b < y)`:
// SQLite uses the index for it, Postgres cannot turn the OR into one index range.
// SQLite has row values since 3.15.
pub fn before<C: Columns>(columns: C, key: C::Key) -> RowCompare<C>;
pub fn after<C: Columns>(columns: C, key: C::Key) -> RowCompare<C>;
```

- `case_when`, `excluded`, `alias!`, `exists`, `single_value`, `returning` and
  `count_distinct` are diesel's (2.3), on both backends. `returning` on SQLite needs
  diesel's `returning_clauses_for_sqlite_3_35` feature: to verify it is on.

## Views

| View | Today | Verdict |
|---|---|---|
| `transaction_with_legs` (`init.sql:177`) | `t.*` + legs as `json_group_array` | delete: two queries (see performance) |
| `wallet_index_with_balance` (`:307`) | balances per index, `SUM_DECIMAL`, `IIF`, `MAX(a, 0)` | keep, per backend |
| `network_state` (`:546`) | a network with assets, routes, endpoints, index as JSON | keep, per backend: the one view that builds JSON |
| `trigger_run_with_jobs` (`:782`) | a run per queued job, `json_each(run.jobs)` | delete: two queries |
| new `wallet_tag` | `(wallet_id, tag)` from `wallet.tags` | add, per backend |

- `wallet_index_with_balance`:
  - both: `CASE` for `IIF`, `CASE WHEN tip > indexed_at THEN tip - indexed_at ELSE 0 END`
    for `MAX(.., 0)`. The rest is portable;
  - SQLite: `SUM_DECIMAL(v)`, dsql's Rust aggregate;
  - Postgres: `SUM_DECIMAL(v::numeric)`, the aggregate from `PG_SUM_DECIMAL`, then
    `::text`. `'-' || amount` cast to `numeric` keeps its sign.
- `network_state`: SQLite keeps `json_group_array` / `json_object`; Postgres uses
  `json_agg(json_build_object(..) ORDER BY ..)::text`. Its `index_job` part reads `q` by
  `scope` once 107 lands, not by `topic = 'index:' || ..`.
- `wallet_tag`:
  - SQLite: `SELECT w.id AS wallet_id, j.value AS tag FROM wallet w, json_each(w.tags) j`;
  - Postgres: `SELECT w.id, t.tag FROM wallet w, jsonb_array_elements_text(w.tags::jsonb) t(tag)`.
- The trigger `network_endpoint_stats_made` (`init.sql:514`): kept, per backend.
  - SQLite: as today, but `ON CONFLICT DO NOTHING` and the time passed in, not
    `strftime`: the trigger body cannot take a parameter, so `updated_at` starts at 0.
  - Postgres: a trigger function with the same insert.

## Views and performance

How each engine runs a view:
- SQLite expands a view as a subquery in `FROM`. The query flattener merges it into the
  outer query when it can (sqlite.org/optoverview.html, "Query Flattening"). It cannot
  when the view's top level has an aggregate or `GROUP BY` in a join, `DISTINCT`,
  `LIMIT`, a compound select, or window functions, or when the view is the right side
  of a `LEFT JOIN` with an aggregate. Then it is computed as a whole, and only some
  `WHERE` terms are pushed into it ("Push-Down Optimization").
- Postgres pulls up a simple view (no aggregate, `DISTINCT`, `LIMIT` or window function at
  its top) into the outer query. Into a grouped subquery it pushes only conditions on
  grouping columns. Materialized views need a refresh: not used.
- Unused view columns are dropped by both once the view is merged; in a non-merged view
  they are computed.
- In SQLite a sort that no index serves stores every result column in the sorter before
  `LIMIT`. Every expression in the select list runs for every candidate row.

Each view and list query:

- `transaction_with_legs` + `find_page` (risk, today):
  - the view merges, but `ORDER BY COALESCE(position, ..) DESC, ..` has no index (only
    `transaction_block`, `init.sql:94`);
  - so SQLite sorts all of a network's transactions, and builds the legs JSON for every
    one of them before the `LIMIT`;
  - fix: two queries (legs only for the page) and an expression index matching the
    order exactly, portable on both:
    ```sql
    CREATE INDEX transaction_page ON "transaction" (chain, network,
        COALESCE(position, 9223372036854775807), COALESCE("order", 0),
        COALESCE(broadcasted_at, 0), txid);
    CREATE INDEX transaction_pending ON "transaction" (chain, network,
        COALESCE(broadcasted_at, 0), txid) WHERE block IS NULL;
    ```
  - the DSL must emit the same expressions as the index (dsql's `coalesce`), or neither
    engine uses it.
- `wallet_index_with_balance`:
  - its top level is a plain join; the `LIMIT 1` and `SUM_DECIMAL` sit inside correlated
    subqueries. It merges on both;
  - `find(id)` is one row: cheap;
  - `read` (a network's indexes) runs the correlated subqueries once per index, each a
    seek of `leg_wallet_index` (`init.sql:168`): linear in indexes, as today;
  - not paged: wallets are paged on `wallet`.
- `network_state` (risk, small):
  - its CTEs group (`GROUP BY chain, network`) and sit on the right of `LEFT JOIN`s, so
    SQLite does not merge them; every read groups all endpoints, assets and routes, then
    picks one network;
  - `index_job` takes `MAX(id) GROUP BY topic` over every `kind = 'index'` row of `q`,
    finished ones included: it grows with job history, and `q_kind` (`init.sql:774`)
    covers unfinished rows only;
  - fine at tens of networks; the `q` part needs an index: `q (kind, scope, id)` with 107;
  - Postgres pushes `chain` / `network` into the grouped parts (grouping columns).
- `wallet_tag` (risk, grows with wallets):
  - `json_each` / `jsonb_array_elements_text` output has no index; `DISTINCT tag ORDER BY
    tag LIMIT n` expands every wallet's tags per page;
  - fine at thousands of wallets; past that a `wallet_tag` table with an index on `tag`
    replaces the view, the DSL unchanged.
- `trigger_run` page: `trigger_run_latest ("trigger", started_at)` (`init.sql:747`) serves
  the keyset on both; the jobs are one `id IN (..)` on `q`'s key.
- `leg::find_page`: `leg_wallet_index (wallet_index_id, position, seq)` serves the keyset
  on both, once the compare is a row value.
- `wallet::find_page`, `find_tags_page`: `wallet` by its key; tags as above.

How to check: an EXPLAIN test per list query on both backends.
- SQLite: `EXPLAIN QUERY PLAN` + `debug_query`; fail on `SCAN <table>` of a big table and
  on `USE TEMP B-TREE FOR ORDER BY`.
- Postgres: `EXPLAIN (FORMAT JSON)` on a seeded database with `enable_seqscan = off`; fail
  on a `Sort` node above the scan, or a `Seq Scan` on a big table.

## JSON

- Storage: `TEXT` on both. Postgres `jsonb` would need casts on every bind, since
  `dsql::Json` binds as `Text` (`packages/dsql/src/types.rs:20`). The check is the type
  only: SQLite `CHECK (json_valid(x))`, Postgres `CHECK ((x::jsonb) IS NOT NULL)`, which
  fails on bad JSON.
- SQL looks inside JSON only here:
  - `wallet_tag` (`json_each` / `jsonb_array_elements_text`);
  - `network_state` (builds JSON: `json_object` / `json_build_object`);
  - the `CHECK` constraints.
- Gone: `json_each` in `leg.rs:606`, `:893`, `wallet_index.rs:455`, `wallet.rs:552`,
  `trigger_run_with_jobs`; `json_extract` in `task.rs:342`; `json_group_*` in `wallet.rs`
  and `transaction_with_legs`; `json_array_length` in `wallet.rs:571`.

## Schema files and types

- `init.sql` (SQLite) and `init.pg.sql` (Postgres), each applied once to an empty
  database with `seed.sql` (portable as is).
- A sync test builds both and compares tables, columns, nullability and the diesel type of
  each column (SQLite `pragma_table_info`, Postgres `information_schema.columns`) against
  `models/schema.rs`.
- Types:

| diesel | SQLite | Postgres |
|---|---|---|
| `Integer` | `INTEGER` | `integer` (32-bit: only where `schema.rs` says `Integer`) |
| `BigInt` (ids, Unix ms) | `INTEGER` | `bigint` |
| `Bool` | `INTEGER` 0/1 | `boolean` |
| `Text` (decimals, JSON, ids) | `TEXT` | `text` |
| `Binary` | `BLOB` | `bytea` |
| `INTEGER PRIMARY KEY AUTOINCREMENT` | as is | `bigint GENERATED BY DEFAULT AS IDENTITY` (by default: the copy tool writes ids) |
| `WITHOUT ROWID` | as is | dropped |
| `CHECK (.. NOT GLOB '*[^a-z0-9-]*')` | as is | `CHECK (id ~ '^[a-z0-9-]+$')` |

- Constraints in `init.pg.sql` are named as SQLite reports them (`CONSTRAINT "trigger.id"`).
  `packages/error/src/diesel.rs:51` then puts the same `constraint` and field in an error
  on both backends.

## The server's `pg` feature

- `apps/server/Cargo.toml`: `sqlite` (default) and `pg`, forwarded to `dsql` and
  `decimal`.
- `config.rs:59`: `--db` is a path (SQLite build) or a URL (Postgres build), env
  `HASHINBOX_DB`.
- `db.rs`:
  - `on_connect` (PRAGMAs, SQL functions) is SQLite-only, in `dsql::sqlite!`;
  - "new": SQLite, the file is missing; Postgres, the schema is absent
    (`to_regclass('q') IS NULL`);
  - migrate runs `init.pg.sql` + `seed.sql` + `PG_SUM_DECIMAL` on Postgres;
  - the pool: TCP keepalive (10 s idle, 5 s interval, 3 probes; 107 relies on it) and TLS
    through diesel-async's custom setup (to verify on 0.9).
- Errors: `packages/error/src/diesel.rs` already maps Postgres' unique, foreign key,
  check, not-null and serialization errors; nothing to add.

## CI, local, copy, backups

- CI: a job with `services: postgres:17`, running
  `cargo test -p hashinbox --no-default-features --features pg` and 107's store suite.
  Each test gets its own database from a template (`CREATE DATABASE t_x TEMPLATE base`).
- Local: `docker run -d -p 5432:5432 -e POSTGRES_PASSWORD=dev postgres:17`, then
  `HASHINBOX_DB=postgres://postgres:dev@localhost/hashinbox`.
- Copy, SQLite to Postgres: a one-shot tool (`tools/dbcopy`, both diesel backends, sync,
  not dsql):
  - server stopped; target empty with `init.pg.sql` applied;
  - table by table in foreign-key order, rows in id order, batches of 1000, one
    transaction per table;
  - then `setval` each identity to its `MAX(id)`;
  - verify: row counts and the first and last id per table match; fail otherwise.
- Backups: SQLite, a file copy while stopped or `VACUUM INTO`; Postgres, `pg_dump` or the
  host's. Documented, not built.

## Steps

1. dsql: `coalesce`, row-value `before` / `after` up to 4 columns; the server uses dsql's
   `sum_decimal` and drops its own.
2. Rewrite every raw query and fragment to DSL, on SQLite only, behavior unchanged, file by
   file: transactions, legs, wallets, wallet indexes, others.
   - delete `transaction_with_legs` and `trigger_run_with_jobs`; add `wallet_tag`;
   - `wallet_index_with_balance` and `network_state` to the portable subset where they can.
3. EXPLAIN tests on SQLite; the `transaction_page` and `transaction_pending` indexes.
4. 107: `scope` + `key`, the `notification` model, locks.
5. The server's `pg` feature compiles: `config.rs`, `db.rs`.
6. `init.pg.sql`, the schema sync test.
7. CI: the Postgres job; the server tests and EXPLAIN tests pass on both.
8. `tools/dbcopy`, with a round-trip test; backup notes in the README.

## Tests to add

- Every rewritten query: its model test passes unchanged on SQLite before and after; a
  query with no test gets one first.
- EXPLAIN, both backends: transactions (3 pages), legs page, wallets page, tags page,
  trigger runs page, jobs page, logs pages.
- Schema sync: both schema files against `schema.rs`.
- Ordering: a page over rows with NULL `position` / `broadcasted_at` gives the same order
  on both backends.
- Collation: ids with `-`, `.`, upper and lower case sort the same on both.
- Constraint errors: a duplicate trigger id gives the same `constraint` and field on both.
- `tools/dbcopy`: copy a seeded SQLite file, then every list endpoint answers the same.

## Open questions

1. Lowest Postgres version supported: 15 or 16? (Nothing here needs more than 12.)
2. TLS to Postgres: required by default, or opt-in (`sslmode` in the URL)?
3. Release: a second image tag for the Postgres build (`:pg`), or Postgres only from
   source?

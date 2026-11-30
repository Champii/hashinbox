//! Keyset paging: a page is the rows after a key, never an `OFFSET`.

use diesel::{
    dsl,
    expression::AsExpression,
    prelude::*,
    sql_types::{Bool, SqlType},
};

/// What a list query reads: at most `limit` rows after key `after` in the
/// list's order (from the first when `None`).
#[derive(Clone, Debug)]
pub struct Page<K> {
    /// The last key of the page before; `None`: the first page.
    pub after: Option<K>,
    /// Rows at most.
    pub limit: i64,
}

/// An item of a keyset-paged list: its key in the list's order, as the
/// cursor names it.
pub trait Keyed {
    /// The item's key.
    fn key(&self) -> String;
}

/// A page of keyed items: the cursor of the next page, `None` unless full.
pub trait Paged {
    /// The next page's cursor.
    fn cursor(&self, limit: i64) -> Option<String>;
}

impl<T: Keyed> Paged for [T] {
    fn cursor(&self, limit: i64) -> Option<String> {
        (i64::try_from(self.len()) == Ok(limit))
            .then(|| self.last().map(Keyed::key))
            .flatten()
    }
}

/// [`after`]'s filter.
pub type After<A, B, X, Y> = dsl::Or<dsl::Gt<A, X>, dsl::And<dsl::Eq<A, X>, dsl::Gt<B, Y>>>;

/// The rows after key `(x, y)` in `(a, b)` order: `a > x OR (a = x AND b > y)`.
/// The tuple comparison `(a, b) > (x, y)`, written so every backend runs it.
pub fn after<A, B, X, Y>(columns: (A, B), key: (X, Y)) -> After<A, B, X, Y>
where
    A: ExpressionMethods + Clone,
    A::SqlType: SqlType,
    B: ExpressionMethods,
    B::SqlType: SqlType,
    X: AsExpression<A::SqlType> + Clone,
    Y: AsExpression<B::SqlType>,
    dsl::Gt<A, X>: Expression<SqlType = Bool>,
    dsl::Eq<A, X>: Expression<SqlType = Bool>,
    dsl::Gt<B, Y>: Expression<SqlType = Bool>,
    dsl::And<dsl::Eq<A, X>, dsl::Gt<B, Y>>: Expression<SqlType = Bool>,
{
    let ((a, b), (x, y)) = (columns, key);
    a.clone().gt(x.clone()).or(a.eq(x).and(b.gt(y)))
}

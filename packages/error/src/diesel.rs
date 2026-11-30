//! A database error by kind: a missing row is not found, a unique violation
//! already exists, a foreign key violation a failed precondition, a check or
//! a missing value an invalid argument, a busy or lost store unavailable, a
//! lost race aborted; anything else internal. The database's own words stay
//! in the cause, never in the message.

use diesel::result::{DatabaseErrorKind, Error as DieselError};

use crate::{Error, Kind};

impl From<DieselError> for Error {
    fn from(error: DieselError) -> Self {
        let (kind, message) = match &error {
            DieselError::NotFound => (Kind::NotFound, "not found"),
            DieselError::DatabaseError(kind, info) => match kind {
                DatabaseErrorKind::UniqueViolation => (Kind::AlreadyExists, "already exists"),
                DatabaseErrorKind::ForeignKeyViolation => {
                    (Kind::FailedPrecondition, "refers to a missing or kept row")
                }
                DatabaseErrorKind::CheckViolation | DatabaseErrorKind::NotNullViolation => {
                    (Kind::InvalidArgument, "a value failed its check")
                }
                DatabaseErrorKind::SerializationFailure => {
                    (Kind::Aborted, "a concurrent change won; try again")
                }
                DatabaseErrorKind::ClosedConnection => (Kind::Unavailable, "the store is down"),
                _ if is_busy(info.message()) => (Kind::Unavailable, "the store is busy"),
                _ => (Kind::Internal, "the store failed"),
            },
            _ => (Kind::Internal, "the store failed"),
        };
        Self::new(kind, message).caused_by(error)
    }
}

/// Whether SQLite answered that another writer holds the store.
fn is_busy(message: &str) -> bool {
    message.contains("database is locked") || message.contains("database is busy")
}

#[cfg(test)]
mod tests {
    use diesel::result::DatabaseErrorInformation;

    use super::*;

    struct Info(&'static str);

    impl DatabaseErrorInformation for Info {
        fn message(&self) -> &str {
            self.0
        }
        fn details(&self) -> Option<&str> {
            None
        }
        fn hint(&self) -> Option<&str> {
            None
        }
        fn table_name(&self) -> Option<&str> {
            None
        }
        fn column_name(&self) -> Option<&str> {
            None
        }
        fn constraint_name(&self) -> Option<&str> {
            None
        }
        fn statement_position(&self) -> Option<i32> {
            None
        }
    }

    fn database(kind: DatabaseErrorKind, message: &'static str) -> Error {
        DieselError::DatabaseError(kind, Box::new(Info(message))).into()
    }

    #[test]
    fn each_database_error_has_its_kind_and_keeps_its_cause() {
        assert_eq!(Error::from(DieselError::NotFound).kind, Kind::NotFound);
        let taken = database(
            DatabaseErrorKind::UniqueViolation,
            "UNIQUE constraint failed: users.email",
        );
        assert_eq!(taken.kind, Kind::AlreadyExists);
        assert_eq!(taken.message, "already exists");
        assert_eq!(
            format!("{taken:#}"),
            "already exists: UNIQUE constraint failed: users.email"
        );
        let missing = database(DatabaseErrorKind::ForeignKeyViolation, "FOREIGN KEY");
        assert_eq!(missing.kind, Kind::FailedPrecondition);
        let locked = database(DatabaseErrorKind::Unknown, "database is locked");
        assert_eq!(locked.kind, Kind::Unavailable);
        let other = database(DatabaseErrorKind::Unknown, "no such table: x");
        assert_eq!(other.kind, Kind::Internal);
    }
}

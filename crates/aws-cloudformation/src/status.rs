//! The status of a stack or of one of its resources. AWS's `StackStatus` and `ResourceStatus` share their words, and a stack
//! event's `ResourceStatus` carries either (the stack's own events carry the stack's), so one enum holds both.
//!
//! Each status is an action and how far it has got ([`Status::parts`]); what the code asks of a status (whether it is still
//! in progress, whether it rolled back) is read from those, never from the spelling.

aws_core::wire_names! {
    /// A stack's or a resource's status.
    #[derive(Default)]
    pub(crate) enum Status {
        #[default]
        CreateInProgress = "CREATE_IN_PROGRESS",
        CreateFailed = "CREATE_FAILED",
        CreateComplete = "CREATE_COMPLETE",
        RollbackInProgress = "ROLLBACK_IN_PROGRESS",
        RollbackFailed = "ROLLBACK_FAILED",
        RollbackComplete = "ROLLBACK_COMPLETE",
        DeleteInProgress = "DELETE_IN_PROGRESS",
        DeleteFailed = "DELETE_FAILED",
        DeleteComplete = "DELETE_COMPLETE",
        DeleteSkipped = "DELETE_SKIPPED",
        UpdateInProgress = "UPDATE_IN_PROGRESS",
        UpdateCompleteCleanupInProgress = "UPDATE_COMPLETE_CLEANUP_IN_PROGRESS",
        UpdateComplete = "UPDATE_COMPLETE",
        UpdateFailed = "UPDATE_FAILED",
        UpdateRollbackInProgress = "UPDATE_ROLLBACK_IN_PROGRESS",
        UpdateRollbackFailed = "UPDATE_ROLLBACK_FAILED",
        UpdateRollbackCompleteCleanupInProgress = "UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS",
        UpdateRollbackComplete = "UPDATE_ROLLBACK_COMPLETE",
        ReviewInProgress = "REVIEW_IN_PROGRESS",
        ImportInProgress = "IMPORT_IN_PROGRESS",
        ImportComplete = "IMPORT_COMPLETE",
        ImportFailed = "IMPORT_FAILED",
        ImportRollbackComplete = "IMPORT_ROLLBACK_COMPLETE",
    }
}

/// What a status is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Create,
    /// A failed create's rollback.
    Rollback,
    Delete,
    Update,
    UpdateRollback,
    /// A stack made by a change set, before it is executed.
    Review,
    Import,
    ImportRollback,
}

/// How far a status's action has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Still running (a clean-up after the work is done counts: something still runs).
    InProgress,
    Complete,
    Failed,
    /// Left alone (a retained resource on delete).
    Skipped,
}

impl Status {
    /// Its action and phase.
    pub(crate) const fn parts(self) -> (Action, Phase) {
        use Action as A;
        use Phase as P;
        match self {
            Self::CreateInProgress => (A::Create, P::InProgress),
            Self::CreateFailed => (A::Create, P::Failed),
            Self::CreateComplete => (A::Create, P::Complete),
            Self::RollbackInProgress => (A::Rollback, P::InProgress),
            Self::RollbackFailed => (A::Rollback, P::Failed),
            Self::RollbackComplete => (A::Rollback, P::Complete),
            Self::DeleteInProgress => (A::Delete, P::InProgress),
            Self::DeleteFailed => (A::Delete, P::Failed),
            Self::DeleteComplete => (A::Delete, P::Complete),
            Self::DeleteSkipped => (A::Delete, P::Skipped),
            Self::UpdateInProgress | Self::UpdateCompleteCleanupInProgress => {
                (A::Update, P::InProgress)
            }
            Self::UpdateComplete => (A::Update, P::Complete),
            Self::UpdateFailed => (A::Update, P::Failed),
            Self::UpdateRollbackInProgress | Self::UpdateRollbackCompleteCleanupInProgress => {
                (A::UpdateRollback, P::InProgress)
            }
            Self::UpdateRollbackFailed => (A::UpdateRollback, P::Failed),
            Self::UpdateRollbackComplete => (A::UpdateRollback, P::Complete),
            Self::ReviewInProgress => (A::Review, P::InProgress),
            Self::ImportInProgress => (A::Import, P::InProgress),
            Self::ImportComplete => (A::Import, P::Complete),
            Self::ImportFailed => (A::Import, P::Failed),
            Self::ImportRollbackComplete => (A::ImportRollback, P::Complete),
        }
    }

    /// Something is still running (`*_IN_PROGRESS`).
    pub(crate) const fn in_progress(self) -> bool {
        matches!(self.parts().1, Phase::InProgress)
    }

    /// Its action is done (`*_COMPLETE`).
    pub(crate) const fn is_complete(self) -> bool {
        matches!(self.parts().1, Phase::Complete)
    }

    /// Its action failed (`*_FAILED`).
    pub(crate) const fn is_failed(self) -> bool {
        matches!(self.parts().1, Phase::Failed)
    }

    /// A delete, in any phase (`DELETE_*`).
    pub(crate) const fn is_delete(self) -> bool {
        matches!(self.parts().0, Action::Delete)
    }

    /// A rollback of any kind, in any phase (`*ROLLBACK*`).
    pub(crate) const fn is_rollback(self) -> bool {
        match self.parts().0 {
            Action::Rollback | Action::UpdateRollback | Action::ImportRollback => true,
            Action::Create | Action::Delete | Action::Update | Action::Review | Action::Import => {
                false
            }
        }
    }

    /// An update's rollback, in any phase (`UPDATE_ROLLBACK_*`).
    pub(crate) const fn is_update_rollback(self) -> bool {
        matches!(self.parts().0, Action::UpdateRollback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The methods say what the spelling said before them: every name, against the suffix and prefix tests they replace.
    #[test]
    fn each_question_agrees_with_the_spelling() {
        for name in Status::NAMES {
            let s = Status::parse(name).unwrap();
            assert_eq!(s.as_str(), *name);
            assert_eq!(s.in_progress(), name.ends_with("_IN_PROGRESS"), "{name}");
            assert_eq!(s.is_complete(), name.ends_with("COMPLETE"), "{name}");
            assert_eq!(s.is_failed(), name.ends_with("FAILED"), "{name}");
            assert_eq!(s.is_delete(), name.starts_with("DELETE"), "{name}");
            assert_eq!(s.is_rollback(), name.contains("ROLLBACK"), "{name}");
            assert_eq!(
                s.is_update_rollback(),
                name.starts_with("UPDATE_ROLLBACK"),
                "{name}"
            );
        }
    }
}

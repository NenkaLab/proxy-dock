//! The profiles (whole boards kept under a name), pure: which there are, which one the board is, and what choosing,
//! saving or deleting one asks first or tells the core (controller.rs `profile_command`).

use routedock_core::profiles::clean_name;
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Clone)]
pub enum Step {
    Nothing,
    Send(Value),
    Ask(Ask),
}

/// What is asked before the core is told.
#[derive(Debug, PartialEq, Clone)]
pub enum Ask {
    /// a name for the board
    Name,
    /// the board is in no profile: another one takes its place
    Replace(String),
    Delete(String),
}

#[derive(Default)]
pub struct Profiles {
    pub list: Vec<String>,
    /// the one the board is ("": none)
    pub current: String,
}

impl Profiles {
    /// The core's {list, current}. Whether anything changed.
    pub fn apply(&mut self, v: &Value) -> bool {
        let Some(list) = v["list"].as_array() else { return false };
        let list: Vec<String> = list.iter().filter_map(|n| n.as_str().map(String::from)).collect();
        let current = v["current"].as_str().unwrap_or("").to_string();
        let changed = (&list, &current) != (&self.list, &self.current);
        (self.list, self.current) = (list, current);
        changed
    }

    /// `name` was chosen. (The core saves the board into its own profile before it leaves it; one in no profile is
    /// only in the undo steps then.)
    pub fn choose(&self, name: &str) -> Step {
        match name {
            n if n == self.current => Step::Nothing,
            n if self.current.is_empty() => Step::Ask(Ask::Replace(n.into())),
            n => Step::Send(json!({"cmd": "profile_load", "name": n})),
        }
    }

    /// The board into the profile it is.
    pub fn save(&self) -> Step {
        self.save_as(&self.current)
    }

    /// `name` to a file (what is asked first: `pages::setfile`).
    pub fn to_file(&self, name: &str) -> Step {
        Step::Send(json!({"cmd": "file_new", "kind": "profile", "what": name}))
    }

    pub fn save_as(&self, name: &str) -> Step {
        clean_name(name).map_or(Step::Nothing, |n| Step::Send(json!({"cmd": "profile_save", "name": n})))
    }

    /// Whether saving as `name` replaces another profile.
    pub fn replaces(&self, name: &str) -> bool {
        clean_name(name).is_some_and(|n| n != self.current && self.list.contains(&n))
    }
}

impl Ask {
    /// What a yes tells the core (`name`: what was entered).
    pub fn yes(&self, profiles: &Profiles, name: &str) -> Step {
        match self {
            Ask::Name => profiles.save_as(name),
            Ask::Replace(n) => Step::Send(json!({"cmd": "profile_load", "name": n})),
            Ask::Delete(n) => Step::Send(json!({"cmd": "profile_delete", "name": n})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_in_no_profile_is_not_replaced_unasked() {
        let mut p = Profiles::default();
        assert!(p.apply(&json!({"list": ["Home", "Work"], "current": ""})));
        assert_eq!(p.choose("Work"), Step::Ask(Ask::Replace("Work".into())));
        assert!(p.apply(&json!({"list": ["Home", "Work"], "current": "Home"})));
        assert!(!p.apply(&json!({"list": ["Home", "Work"], "current": "Home"})));
        assert_eq!(p.choose("Home"), Step::Nothing);
        assert_eq!(p.choose("Work"), Step::Send(json!({"cmd": "profile_load", "name": "Work"})));
    }

    #[test]
    fn a_name_is_cleaned_and_one_taken_is_told() {
        let p = Profiles { list: vec!["Home".into(), "Work".into()], current: "Home".into() };
        assert_eq!(Ask::Name.yes(&p, "  "), Step::Nothing);
        assert_eq!(Ask::Name.yes(&p, " Travel "), Step::Send(json!({"cmd": "profile_save", "name": "Travel"})));
        assert_eq!(["Work ", "Home", "Trip"].map(|n| p.replaces(n)), [true, false, false]);
    }
}

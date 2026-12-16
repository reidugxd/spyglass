//! Plain-language names for events and results (M7.1 step 2, Simple mode). Static strings only:
//! the table formats a row once and caches it, and nothing here allocates.
//! The raw names stay one hover away (the tooltips always show both).

use tracer_engine::model::{Kind, Op};

/// What an event did, in words anyone can read. `kind` separates a file Open from a registry one.
pub fn what(kind: Kind, op: Op) -> &'static str {
    let reg = kind == Kind::Registry;
    match op {
        Op::Start => "Started program",
        Op::Stop => "Program exited",
        Op::Load => "Loaded library (DLL)",
        Op::Unload => "Unloaded library (DLL)",
        Op::Create => "Created file",
        Op::Open if reg => "Opened registry key",
        Op::Open => "Opened file",
        Op::Read => "Read file",
        Op::Write => "Wrote to file",
        Op::Delete if reg => "Deleted registry key",
        Op::Delete => "Deleted file",
        Op::Rename => "Renamed file",
        Op::Link => "Linked file",
        Op::CreateKey => "Created registry key",
        Op::OpenKey => "Opened registry key",
        Op::DeleteKey => "Deleted registry key",
        Op::SetValue => "Changed registry value",
        Op::DeleteValue => "Deleted registry value",
        Op::Connect => "Connected to the internet",
        Op::Accept => "Accepted a connection",
        Op::Send => "Sent data",
        Op::Recv => "Received data",
    }
}

/// A failure in plain words; the raw status name when there is no plain version.
pub fn result(raw: &str) -> &str {
    match raw {
        "OBJECT_NAME_NOT_FOUND" => "Not found",
        "OBJECT_PATH_NOT_FOUND" => "Folder not found",
        "ACCESS_DENIED" => "Access denied",
        "SHARING_VIOLATION" => "In use by another program",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_the_brief() {
        assert_eq!(what(Kind::File, Op::Write), "Wrote to file");
        assert_eq!(what(Kind::File, Op::Read), "Read file");
        assert_eq!(what(Kind::File, Op::Create), "Created file");
        assert_eq!(what(Kind::File, Op::Delete), "Deleted file");
        assert_eq!(what(Kind::File, Op::Rename), "Renamed file");
        assert_eq!(what(Kind::Registry, Op::OpenKey), "Opened registry key");
        assert_eq!(what(Kind::Registry, Op::CreateKey), "Created registry key");
        assert_eq!(what(Kind::Registry, Op::SetValue), "Changed registry value");
        assert_eq!(what(Kind::Process, Op::Start), "Started program");
        assert_eq!(what(Kind::Process, Op::Stop), "Program exited");
        assert_eq!(what(Kind::Image, Op::Load), "Loaded library (DLL)");
    }

    #[test]
    fn results_are_plain_and_unknown_ones_stay_raw() {
        assert_eq!(result("OBJECT_NAME_NOT_FOUND"), "Not found");
        assert_eq!(result("OBJECT_PATH_NOT_FOUND"), "Folder not found");
        assert_eq!(result("ACCESS_DENIED"), "Access denied");
        assert_eq!(result("SHARING_VIOLATION"), "In use by another program");
        assert_eq!(result("REPARSE"), "REPARSE");
    }

    #[test]
    fn the_longest_plain_result_fits_the_simple_result_column() {
        // The column holds 28 characters: a cross, a space and the text.
        assert!(2 + result("SHARING_VIOLATION").chars().count() <= 28);
    }
}

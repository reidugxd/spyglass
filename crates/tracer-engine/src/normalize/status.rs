//! NTSTATUS helpers shared by the file and registry normalizers.

/// NTSTATUS values worth a readable name (the common outcomes of opens and registry calls).
pub fn status_name(status: u32) -> Option<&'static str> {
    Some(match status {
        0x0000_0000 => "SUCCESS",
        // Registry symbolic links and virtualization make the kernel retry a lookup; the real
        // operation follows as a separate event.
        0x0000_0104 => "REPARSE",
        0x0000_0368 => "REPARSE_GLOBAL",
        0xC000_000D => "INVALID_PARAMETER",
        0xC000_000F => "NO_SUCH_FILE",
        0xC000_0022 => "ACCESS_DENIED",
        0xC000_0034 => "OBJECT_NAME_NOT_FOUND",
        0xC000_0035 => "OBJECT_NAME_COLLISION",
        0xC000_003A => "OBJECT_PATH_NOT_FOUND",
        0xC000_0043 => "SHARING_VIOLATION",
        0xC000_0056 => "DELETE_PENDING",
        0xC000_0061 => "PRIVILEGE_NOT_HELD",
        0xC000_00BA => "FILE_IS_A_DIRECTORY",
        0xC000_0103 => "NOT_A_DIRECTORY",
        0xC000_0428 => "KEY_HAS_CHILDREN",
        _ => return None,
    })
}

/// NT_ERROR(): severity bits 11.
pub fn is_error(status: u32) -> bool {
    status >> 30 == 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_severity() {
        assert_eq!(status_name(0xC000_0034), Some("OBJECT_NAME_NOT_FOUND"));
        assert_eq!(status_name(0x104), Some("REPARSE"));
        assert_eq!(status_name(0xC123_4567), None);
        assert!(is_error(0xC000_0001) && !is_error(0x8000_0005) && !is_error(0x104));
    }
}

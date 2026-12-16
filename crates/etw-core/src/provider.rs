//! Provider GUIDs and keyword masks, all verified on-machine (see docs/ETW-NOTES.md).

use windows::core::GUID;

/// `TRACE_LEVEL_INFORMATION`.
pub const LEVEL_INFORMATION: u8 = 4;
/// `TRACE_LEVEL_VERBOSE`.
pub const LEVEL_VERBOSE: u8 = 5;

/// A provider to enable in a session.
#[derive(Debug, Clone, Copy)]
pub struct Provider {
    pub name: &'static str,
    pub guid: GUID,
    /// `MatchAnyKeyword` passed to `EnableTraceEx2`.
    pub keywords: u64,
    /// If non-empty, only these event IDs are delivered (`EVENT_FILTER_TYPE_EVENT_ID`,
    /// filter-in, at most 64). Applied by ETW at the source, before any copy is made.
    pub event_ids: &'static [u16],
    /// `Level` passed to `EnableTraceEx2` (4 = `TRACE_LEVEL_INFORMATION`, 5 = verbose).
    pub level: u8,
}

pub mod process_kw {
    pub const PROCESS: u64 = 0x10;
    pub const IMAGE: u64 = 0x40;
}

pub mod file_kw {
    pub const FILENAME: u64 = 0x10;
    /// Floods the session; deliberately NOT part of any default mask.
    pub const FILEIO: u64 = 0x20;
    pub const OP_END: u64 = 0x40;
    pub const CREATE: u64 = 0x80;
    pub const READ: u64 = 0x100;
    pub const WRITE: u64 = 0x200;
    pub const DELETE_PATH: u64 = 0x400;
    pub const RENAME_SETLINK_PATH: u64 = 0x800;
    pub const CREATE_NEW_FILE: u64 = 0x1000;
}

pub mod registry_kw {
    pub const CLOSE_KEY: u64 = 0x1;
    pub const SET_VALUE_KEY: u64 = 0x100;
    pub const DELETE_VALUE_KEY: u64 = 0x200;
    pub const CREATE_KEY: u64 = 0x1000;
    pub const OPEN_KEY: u64 = 0x2000;
    pub const DELETE_KEY: u64 = 0x4000;
}

pub const KERNEL_PROCESS: Provider = Provider {
    name: "Microsoft-Windows-Kernel-Process",
    guid: GUID::from_u128(0x22FB2CD6_0E7B_422B_A0C7_2FAD1FD0E716),
    keywords: process_kw::PROCESS | process_kw::IMAGE,
    event_ids: &[],
    level: LEVEL_INFORMATION,
};

pub const KERNEL_FILE: Provider = Provider {
    name: "Microsoft-Windows-Kernel-File",
    guid: GUID::from_u128(0xEDD08927_9CC4_4E65_B970_C2560FB5C289),
    // FILEIO (0x20) is needed for Close (14) and OperationEnd (24), but on its own it floods
    // the session, so it is only ever enabled together with `FILE_EVENT_IDS`.
    keywords: file_kw::FILENAME
        | file_kw::FILEIO
        | file_kw::OP_END
        | file_kw::CREATE
        | file_kw::READ
        | file_kw::WRITE
        | file_kw::DELETE_PATH
        | file_kw::RENAME_SETLINK_PATH
        | file_kw::CREATE_NEW_FILE,
    event_ids: FILE_EVENT_IDS,
    level: LEVEL_INFORMATION,
};

/// Kernel-File events we use: NameCreate, NameDelete, Create, Close, Read, Write, OperationEnd,
/// DeletePath, RenamePath, SetLinkPath, CreateNewFile.
pub const FILE_EVENT_IDS: &[u16] = &[10, 11, 12, 14, 15, 16, 24, 26, 27, 28, 30];

/// Same without OperationEnd (24): measures what the Create status costs. Creates then
/// cannot be completed and are reported with `status: null` after a timeout.
pub const FILE_EVENT_IDS_NO_STATUS: &[u16] = &[10, 11, 12, 14, 15, 16, 26, 27, 28, 30];

pub const KERNEL_REGISTRY: Provider = Provider {
    name: "Microsoft-Windows-Kernel-Registry",
    guid: GUID::from_u128(0x70EB4F03_C1DE_4F73_A051_33D13D5413BD),
    keywords: registry_kw::CREATE_KEY
        | registry_kw::OPEN_KEY
        | registry_kw::DELETE_KEY
        | registry_kw::SET_VALUE_KEY
        | registry_kw::DELETE_VALUE_KEY
        | registry_kw::CLOSE_KEY,
    event_ids: &[],
    level: LEVEL_INFORMATION,
};

/// Microsoft-Windows-Kernel-Network (verified on this machine, docs/ETW-NOTES.md "M8 network"):
/// keywords IPV4 0x10 and IPV6 0x20. Only metadata is ever used (addresses, ports, byte counts).
pub const KERNEL_NETWORK: Provider = Provider {
    name: "Microsoft-Windows-Kernel-Network",
    guid: GUID::from_u128(0x7DD42A49_5329_4832_8DFD_43D979153A88),
    keywords: 0x30,
    event_ids: NETWORK_EVENT_IDS,
    level: LEVEL_INFORMATION,
};

/// Kernel-Network events we use. TCPv4 10 send, 11 recv, 12 connect attempt, 13 disconnect, 15 connection
/// established (accept), 17 connect failed; TCPv6 are those +16 (26, 27, 28, 29, 31); UDP 42/43 (v4)
/// and 58/59 (v6) send/recv. Retransmit (14/30) and "copied" (18/34) are left out.
pub const NETWORK_EVENT_IDS: &[u16] = &[10, 11, 12, 13, 15, 17, 26, 27, 28, 29, 31, 42, 43, 58, 59];

/// Microsoft-Windows-DNS-Client, event 3008 (a query completed: QueryName, QueryStatus, QueryResults),
/// logged by the process that asked. Used only to learn which domain an address belongs to.
pub const DNS_CLIENT: Provider = Provider {
    name: "Microsoft-Windows-DNS-Client",
    guid: GUID::from_u128(0x1C95126E_7EEA_49A9_A3FE_A378B03DDB4D),
    keywords: 0x8000_0000_0000_0000,
    event_ids: DNS_EVENT_IDS,
    level: LEVEL_INFORMATION,
};

pub const DNS_EVENT_IDS: &[u16] = &[3008];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_match_manifest() {
        assert_eq!(
            KERNEL_PROCESS.guid,
            GUID::try_from("22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716").unwrap()
        );
        assert_eq!(
            KERNEL_FILE.guid,
            GUID::try_from("EDD08927-9CC4-4E65-B970-C2560FB5C289").unwrap()
        );
        assert_eq!(
            KERNEL_REGISTRY.guid,
            GUID::try_from("70EB4F03-C1DE-4F73-A051-33D13D5413BD").unwrap()
        );
    }

    #[test]
    fn keyword_masks_are_as_documented() {
        assert_eq!(KERNEL_PROCESS.keywords, 0x50);
        assert_eq!(KERNEL_REGISTRY.keywords, 0x7301);
        assert_ne!(
            KERNEL_FILE.keywords & file_kw::FILEIO,
            0,
            "Close needs FILEIO"
        );
        assert!(
            !KERNEL_FILE.event_ids.is_empty() && KERNEL_FILE.event_ids.len() <= 64,
            "FILEIO must never be enabled without the event-id filter"
        );
        assert!(
            KERNEL_FILE.event_ids.contains(&14),
            "Close is why FILEIO is on"
        );
    }

    #[test]
    fn registry_mask_has_no_query_or_enum_bits() {
        // QuerySecurity 0x2, SetSecurity 0x4, EnumValue 0x10, QueryMultiple 0x20,
        // SetInformation 0x40, Flush 0x80, QueryValue 0x400, EnumKey 0x800, QueryKey 0x8000.
        let forbidden = 0x2 | 0x4 | 0x10 | 0x20 | 0x40 | 0x80 | 0x400 | 0x800 | 0x8000;
        assert_eq!(KERNEL_REGISTRY.keywords & forbidden, 0);
    }
}

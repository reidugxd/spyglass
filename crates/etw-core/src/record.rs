//! `OwnedEvent`: an event copied out of ETW's buffers so it can outlive the callback.

use windows::Win32::System::Diagnostics::Etw::{
    EVENT_HEADER, EVENT_HEADER_FLAG_32_BIT_HEADER, EVENT_HEADER_FLAG_64_BIT_HEADER, EVENT_RECORD,
};
use windows::core::GUID;

/// Header plus a copy of the user data. Extended data (stacks, SIDs, ...) is not copied yet;
/// the manifest-based kernel providers we use do not need it for decoding.
#[derive(Clone)]
pub struct OwnedEvent {
    pub header: EVENT_HEADER,
    pub user_data: Vec<u8>,
}

impl OwnedEvent {
    /// Copies the event. Called from the ETW callback, so it must not panic.
    pub fn from_record(rec: &EVENT_RECORD) -> Self {
        let len = usize::from(rec.UserDataLength);
        let user_data = if rec.UserData.is_null() || len == 0 {
            Vec::new()
        } else {
            // SAFETY: ETW guarantees `UserData` points at `UserDataLength` readable bytes
            // for the duration of the callback; we copy them immediately.
            unsafe { std::slice::from_raw_parts(rec.UserData.cast::<u8>(), len) }.to_vec()
        };
        Self {
            header: rec.EventHeader,
            user_data,
        }
    }

    /// Builds an event without ETW, for tests of code that consumes `OwnedEvent`.
    #[doc(hidden)]
    pub fn synthetic(provider: GUID, id: u16, version: u8, pid: u32, tid: u32, ts: i64) -> Self {
        let mut header = EVENT_HEADER {
            ProviderId: provider,
            ProcessId: pid,
            ThreadId: tid,
            TimeStamp: ts,
            Flags: EVENT_HEADER_FLAG_64_BIT_HEADER as u16,
            ..EVENT_HEADER::default()
        };
        header.EventDescriptor.Id = id;
        header.EventDescriptor.Version = version;
        Self {
            header,
            user_data: Vec::new(),
        }
    }

    /// Bytes an event with `payload_len` bytes of user data occupies while queued; the unit of the
    /// queue budget. It is the struct, the 8-byte state word of the channel slot that holds it, and
    /// (when there is a payload) the payload plus about 16 bytes of allocator header and rounding.
    /// Fitted to the release-build measurement `real_memory_versus_budget`: real cost 150, 198, 260
    /// and 386 bytes for payloads of 24, 64, 128 and 256 bytes, against 152, 192, 256 and 384 here.
    pub fn footprint_for(payload_len: usize) -> usize {
        const SLOT_STATE: usize = 8;
        const HEAP_BLOCK_OVERHEAD: usize = 16;
        let payload = if payload_len == 0 {
            0
        } else {
            payload_len + HEAP_BLOCK_OVERHEAD
        };
        size_of::<Self>() + SLOT_STATE + payload
    }

    /// Bytes this event occupies while queued (see [`footprint_for`](Self::footprint_for)).
    pub fn footprint(&self) -> usize {
        Self::footprint_for(self.user_data.len())
    }

    pub fn provider(&self) -> GUID {
        self.header.ProviderId
    }
    pub fn id(&self) -> u16 {
        self.header.EventDescriptor.Id
    }
    pub fn version(&self) -> u8 {
        self.header.EventDescriptor.Version
    }
    pub fn opcode(&self) -> u8 {
        self.header.EventDescriptor.Opcode
    }
    pub fn pid(&self) -> u32 {
        self.header.ProcessId
    }
    pub fn tid(&self) -> u32 {
        self.header.ThreadId
    }
    /// FILETIME (we never set RAW_TIMESTAMP).
    pub fn timestamp(&self) -> i64 {
        self.header.TimeStamp
    }

    /// Size of a `Pointer` property: depends on the event header flags, never assumed.
    pub fn pointer_size(&self) -> usize {
        let f = u32::from(self.header.Flags);
        if f & EVENT_HEADER_FLAG_32_BIT_HEADER != 0 {
            4
        } else if f & EVENT_HEADER_FLAG_64_BIT_HEADER != 0 {
            8
        } else {
            size_of::<usize>()
        }
    }

    /// Rebuilds an `EVENT_RECORD` pointing into `self`, as TDH wants one. Valid only while
    /// `self` is neither moved nor dropped.
    pub(crate) fn to_event_record(&self) -> EVENT_RECORD {
        EVENT_RECORD {
            EventHeader: self.header,
            UserDataLength: u16::try_from(self.user_data.len()).unwrap_or(u16::MAX),
            UserData: self.user_data.as_ptr().cast_mut().cast(),
            ..EVENT_RECORD::default()
        }
    }
}

impl std::fmt::Debug for OwnedEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedEvent")
            .field("provider", &self.provider())
            .field("id", &self.id())
            .field("version", &self.version())
            .field("pid", &self.pid())
            .field("len", &self.user_data.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(flags: u16) -> OwnedEvent {
        let header = EVENT_HEADER {
            Flags: flags,
            ..EVENT_HEADER::default()
        };
        OwnedEvent {
            header,
            user_data: vec![1, 2, 3],
        }
    }

    #[test]
    fn pointer_size_follows_header_flags() {
        assert_eq!(ev(EVENT_HEADER_FLAG_32_BIT_HEADER as u16).pointer_size(), 4);
        assert_eq!(ev(EVENT_HEADER_FLAG_64_BIT_HEADER as u16).pointer_size(), 8);
    }

    #[test]
    fn from_record_copies_user_data() {
        let mut data = [9u8, 8, 7, 6];
        let rec = EVENT_RECORD {
            UserData: data.as_mut_ptr().cast(),
            UserDataLength: 4,
            ..EVENT_RECORD::default()
        };
        let owned = OwnedEvent::from_record(&rec);
        assert_eq!(owned.user_data, [9, 8, 7, 6]);
        assert_ne!(
            owned.user_data.as_ptr(),
            data.as_ptr(),
            "must be a copy, not a view"
        );
    }

    #[test]
    fn from_record_handles_null_and_empty() {
        let rec = EVENT_RECORD::default();
        assert!(OwnedEvent::from_record(&rec).user_data.is_empty());
    }

    #[test]
    fn rebuilt_record_points_into_self() {
        let e = ev(0);
        let r = e.to_event_record();
        assert_eq!(r.UserDataLength, 3);
        assert_eq!(r.UserData.cast_const().cast::<u8>(), e.user_data.as_ptr());
    }
}

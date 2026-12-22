//! `OwnedEvent`: an event copied out of ETW's buffers so it can outlive the callback.

use windows::Win32::System::Diagnostics::Etw::{
    EVENT_HEADER, EVENT_HEADER_EXT_TYPE_STACK_TRACE32, EVENT_HEADER_EXT_TYPE_STACK_TRACE64,
    EVENT_HEADER_FLAG_32_BIT_HEADER, EVENT_HEADER_FLAG_64_BIT_HEADER, EVENT_RECORD,
};
use windows::core::GUID;

/// Header plus a copy of the user data and, when the session asks for stacks, the call stack. Other
/// extended data (SIDs, ...) is not copied: decoding does not need it.
#[derive(Clone)]
pub struct OwnedEvent {
    pub header: EVENT_HEADER,
    pub user_data: Vec<u8>,
    /// User-mode return addresses, innermost first. `None` when there is no user frame.
    pub stack: Option<Box<[u64]>>,
}

/// Lowest 64-bit kernel address. Kernel frames cannot be named here and only fill the queue.
/// shortcut: every consumer loses them; make it a session option when a DPC/ISR analyzer needs them.
const KERNEL_SPACE: u64 = 0xFFFF_0000_0000_0000;

/// The stack among an event's extended data: an 8-byte match id, then the addresses.
fn stack_of(rec: &EVENT_RECORD) -> Option<Box<[u64]>> {
    if rec.ExtendedDataCount == 0 || rec.ExtendedData.is_null() {
        return None;
    }
    // SAFETY: ETW guarantees `ExtendedData` holds `ExtendedDataCount` items during the callback.
    let items =
        unsafe { std::slice::from_raw_parts(rec.ExtendedData, usize::from(rec.ExtendedDataCount)) };
    for item in items {
        let wide = match u32::from(item.ExtType) {
            EVENT_HEADER_EXT_TYPE_STACK_TRACE64 => 8,
            EVENT_HEADER_EXT_TYPE_STACK_TRACE32 => 4,
            _ => continue,
        };
        if item.DataPtr == 0 || item.DataSize < 8 {
            continue;
        }
        // SAFETY: the item points at `DataSize` readable bytes for the duration of the callback.
        let data = unsafe {
            std::slice::from_raw_parts(item.DataPtr as *const u8, usize::from(item.DataSize))
        };
        let user: Box<[u64]> = data[8..]
            .chunks_exact(wide)
            .map(|c| {
                let mut a = [0u8; 8];
                a[..wide].copy_from_slice(c);
                u64::from_le_bytes(a)
            })
            .filter(|&a| a < KERNEL_SPACE)
            .collect();
        return (!user.is_empty()).then_some(user);
    }
    None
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
            stack: stack_of(rec),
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
            stack: None,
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
        let stack = self.stack.as_ref().map_or(0, |s| size_of_val(&**s) + 16);
        Self::footprint_for(self.user_data.len()) + stack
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
            stack: None,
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
    fn from_record_copies_the_stack_from_the_extended_data() {
        use windows::Win32::System::Diagnostics::Etw::EVENT_HEADER_EXTENDED_DATA_ITEM;
        // Match id, then two addresses.
        let data: [u64; 3] = [0, 0x7ff6_0000_1234, 0xffff_f800_0000_0001];
        let mut item = EVENT_HEADER_EXTENDED_DATA_ITEM {
            ExtType: EVENT_HEADER_EXT_TYPE_STACK_TRACE64 as u16,
            DataSize: size_of_val(&data) as u16,
            DataPtr: data.as_ptr() as u64,
            ..Default::default()
        };
        let rec = EVENT_RECORD {
            ExtendedDataCount: 1,
            ExtendedData: &mut item,
            ..Default::default()
        };
        let owned = OwnedEvent::from_record(&rec);
        assert_eq!(
            owned.stack.as_deref(),
            Some(&data[1..2]),
            "kernel frame cut"
        );
        assert!(owned.footprint() > OwnedEvent::footprint_for(0));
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

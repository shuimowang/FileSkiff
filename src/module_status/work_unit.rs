//! Built-in Windows 11 Work Unit provider. No manifest installation,
//! registry edits or background polling. Publishing is best effort on older OSes.
//! https://learn.microsoft.com/windows/win32/perfctrs/using-workunit-perf_counters
use windows_sys::{
    Win32::{Foundation::HANDLE, System::Performance::*},
    core::GUID,
};

const PROVIDER: GUID = GUID::from_u128(0x259c400d_d6de_59ef_3655_4a62cb1f9c41);
const SET: GUID = GUID::from_u128(0xdd36a036_c923_4794_b696_70577630b5cf);

#[repr(C)]
struct Template {
    header: PERF_COUNTERSET_INFO,
    counters: [PERF_COUNTER_INFO; 2],
}
fn counter(id: u32) -> PERF_COUNTER_INFO {
    PERF_COUNTER_INFO {
        CounterId: id,
        Type: 0x10000, // PERF_COUNTER_RAWCOUNT
        Attrib: PERF_ATTRIB_BY_REFERENCE,
        Size: size_of::<u32>() as u32,
        DetailLevel: PERF_DETAIL_NOVICE,
        Scale: -1,
        Offset: (id - 1) * size_of::<usize>() as u32,
    }
}

pub(super) struct Unit {
    title: &'static str,
    provider: HANDLE,
    instance: *mut PERF_COUNTERSET_INSTANCE,
    // Perflib keeps pointers to these values until we remove the instance.
    ids: Box<[u32; 2]>,
}
impl Unit {
    pub(super) fn matches(&self, owner: u32, title: &str) -> bool {
        self.ids[0] == owner && self.title == title
    }

    pub(super) fn new(owner: u32, title: &'static str) -> Option<Self> {
        let pid = std::process::id();
        let name = format!("WorkUnit|1|{pid}|{owner}|{title}");
        if owner == 0 || title.contains(['|', '\0']) {
            return None;
        }
        let label: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut provider = std::ptr::null_mut();
        unsafe {
            if PerfStartProvider(&PROVIDER, None, &mut provider) != 0 {
                return None;
            }
            let mut state = Self {
                title,
                provider,
                instance: std::ptr::null_mut(),
                ids: Box::new([owner, pid]),
            };
            let mut schema = Template {
                header: PERF_COUNTERSET_INFO {
                    CounterSetGuid: SET,
                    ProviderGuid: PROVIDER,
                    NumCounters: 2,
                    InstanceType: PERF_COUNTERSET_MULTI_INSTANCES,
                },
                counters: [counter(1), counter(2)],
            };
            if PerfSetCounterSetInfo(provider, &mut schema.header, size_of::<Template>() as u32)
                != 0
            {
                return None;
            }
            state.instance = PerfCreateInstance(provider, &SET, label.as_ptr(), 1);
            if state.instance.is_null() {
                return None;
            }
            for (i, value) in state.ids.iter().enumerate() {
                if PerfSetCounterRefValue(
                    provider,
                    state.instance,
                    i as u32 + 1,
                    (value as *const u32).cast(),
                ) != 0
                {
                    return None;
                }
            }
            Some(state)
        }
    }
}
impl Drop for Unit {
    fn drop(&mut self) {
        unsafe {
            if !self.instance.is_null() {
                PerfDeleteInstance(self.provider, self.instance);
            }
            PerfStopProvider(self.provider);
        }
    }
}

//! Native macOS IOKit HID gamepad layout and poller.
//!
//! The HID element mapper and `Controller` state machine are platform-independent
//! so unit tests run on every target. Only the IOKit / CoreFoundation bindings in
//! `native` are macOS-specific.

use std::collections::{BTreeMap, BTreeSet};

const DEADZONE: f32 = 0.15;

const PAGE_GENERIC_DESKTOP: u32 = 0x01;
const PAGE_SIMULATION: u32 = 0x02;
const PAGE_BUTTON: u32 = 0x09;
const PAGE_CONSUMER: u32 = 0x0C;

const USAGE_X: u32 = 0x30;
const USAGE_Y: u32 = 0x31;
const USAGE_Z: u32 = 0x32;
const USAGE_RX: u32 = 0x33;
const USAGE_RY: u32 = 0x34;
const USAGE_RZ: u32 = 0x35;
const USAGE_HAT_SWITCH: u32 = 0x39;
const USAGE_DPAD_UP: u32 = 0x90;
const USAGE_DPAD_DOWN: u32 = 0x91;
const USAGE_DPAD_RIGHT: u32 = 0x92;
const USAGE_DPAD_LEFT: u32 = 0x93;

const USAGE_ACCELERATOR: u32 = 0xC4;
const USAGE_BRAKE: u32 = 0xC5;

const USAGE_AC_HOME: u32 = 0x0223;
const USAGE_AC_BACK: u32 = 0x0224;

/// A single polled HID input element value together with its logical range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ElementReading {
    pub usage_page: u32,
    pub usage: u32,
    pub logical_min: i64,
    pub logical_max: i64,
    pub value: i64,
}

/// Complete point-in-time snapshot of one attached HID controller.
#[derive(Clone, Debug, Default)]
pub(super) struct Snapshot {
    pub device_id: u64,
    pub elements: Vec<ElementReading>,
}

/// Selected controller state tracker mirroring the Windows XInput backend.
#[derive(Debug, Default)]
pub(super) struct Controller {
    device_id: Option<u64>,
}

impl Controller {
    pub fn device_id(&self) -> Option<u64> {
        self.device_id
    }

    pub fn poll(
        &mut self,
        buttons: &mut BTreeSet<String>,
        axes: &mut BTreeMap<String, f32>,
        read: impl FnOnce(Option<u64>) -> Option<Snapshot>,
    ) {
        let snapshot = read(self.device_id);
        // HID snapshots report the full state, including released controls.
        buttons.clear();
        axes.clear();
        let Some(snapshot) = snapshot else {
            self.device_id = None;
            return;
        };
        self.device_id = Some(snapshot.device_id);
        apply_snapshot(&snapshot.elements, buttons, axes);
    }
}

pub(super) fn is_mapped_usage(usage_page: u32, usage: u32) -> bool {
    match usage_page {
        PAGE_BUTTON => (1..=15).contains(&usage),
        PAGE_GENERIC_DESKTOP => matches!(
            usage,
            USAGE_X
                | USAGE_Y
                | USAGE_Z
                | USAGE_RX
                | USAGE_RY
                | USAGE_RZ
                | USAGE_HAT_SWITCH
                | USAGE_DPAD_UP
                | USAGE_DPAD_DOWN
                | USAGE_DPAD_RIGHT
                | USAGE_DPAD_LEFT
        ),
        PAGE_SIMULATION => matches!(usage, USAGE_ACCELERATOR | USAGE_BRAKE),
        PAGE_CONSUMER => matches!(usage, USAGE_AC_HOME | USAGE_AC_BACK),
        _ => false,
    }
}

fn button_name(usage: u32) -> Option<&'static str> {
    match usage {
        1 => Some("GamepadSouth"),
        2 => Some("GamepadEast"),
        3 => Some("GamepadWest"),
        4 => Some("GamepadNorth"),
        5 => Some("GamepadLB"),
        6 => Some("GamepadRB"),
        7 => Some("GamepadBack"),
        8 => Some("GamepadStart"),
        9 => Some("GamepadHome"),
        10 => Some("GamepadL3"),
        11 => Some("GamepadR3"),
        12 => Some("GamepadDPadUp"),
        13 => Some("GamepadDPadDown"),
        14 => Some("GamepadDPadLeft"),
        15 => Some("GamepadDPadRight"),
        _ => None,
    }
}

fn normalize_stick(raw: i64, logical_min: i64, logical_max: i64, invert: bool) -> f32 {
    if logical_max <= logical_min {
        return 0.0;
    }
    let span = logical_max as f64 - logical_min as f64;
    let unit = ((raw as f64 - logical_min as f64) / span).clamp(0.0, 1.0);
    let centered = (unit * 2.0 - 1.0) as f32;
    let oriented = if invert { -centered } else { centered };
    if oriented.abs() < DEADZONE {
        0.0
    } else {
        oriented
    }
}

fn normalize_trigger(raw: i64, logical_min: i64, logical_max: i64) -> f32 {
    if logical_max <= logical_min {
        return 0.0;
    }
    let span = logical_max as f64 - logical_min as f64;
    ((raw as f64 - logical_min as f64) / span).clamp(0.0, 1.0) as f32
}

fn apply_hat_switch(buttons: &mut BTreeSet<String>, raw: i64, logical_min: i64, logical_max: i64) {
    if logical_max <= logical_min || raw < logical_min || raw > logical_max {
        return;
    }
    let span = logical_max.abs_diff(logical_min);
    let step = raw.abs_diff(logical_min);
    let dirs: &[&str] = match span {
        7 => match step {
            0 => &["GamepadDPadUp"],
            1 => &["GamepadDPadUp", "GamepadDPadRight"],
            2 => &["GamepadDPadRight"],
            3 => &["GamepadDPadDown", "GamepadDPadRight"],
            4 => &["GamepadDPadDown"],
            5 => &["GamepadDPadDown", "GamepadDPadLeft"],
            6 => &["GamepadDPadLeft"],
            7 => &["GamepadDPadUp", "GamepadDPadLeft"],
            _ => &[],
        },
        3 => match step {
            0 => &["GamepadDPadUp"],
            1 => &["GamepadDPadRight"],
            2 => &["GamepadDPadDown"],
            3 => &["GamepadDPadLeft"],
            _ => &[],
        },
        _ => &[],
    };
    for dir in dirs {
        buttons.insert((*dir).into());
    }
}

fn apply_snapshot(
    elements: &[ElementReading],
    buttons: &mut BTreeSet<String>,
    axes: &mut BTreeMap<String, f32>,
) {
    let has_rx_ry = elements
        .iter()
        .any(|e| e.usage_page == PAGE_GENERIC_DESKTOP && matches!(e.usage, USAGE_RX | USAGE_RY));
    let has_sim_triggers = elements.iter().any(|e| {
        e.usage_page == PAGE_SIMULATION && matches!(e.usage, USAGE_BRAKE | USAGE_ACCELERATOR)
    });

    for elem in elements {
        match elem.usage_page {
            PAGE_BUTTON => {
                if elem.value != 0
                    && let Some(name) = button_name(elem.usage)
                {
                    buttons.insert(name.into());
                }
            }
            PAGE_CONSUMER => {
                if elem.value != 0 {
                    match elem.usage {
                        USAGE_AC_HOME => {
                            buttons.insert("GamepadHome".into());
                        }
                        USAGE_AC_BACK => {
                            buttons.insert("GamepadBack".into());
                        }
                        _ => {}
                    }
                }
            }
            PAGE_GENERIC_DESKTOP => match elem.usage {
                USAGE_X => {
                    axes.insert(
                        "gamepad_lx".into(),
                        normalize_stick(elem.value, elem.logical_min, elem.logical_max, false),
                    );
                }
                USAGE_Y => {
                    // HID Y increases downward; invert to match Linux and XInput upward-positive Y.
                    axes.insert(
                        "gamepad_ly".into(),
                        normalize_stick(elem.value, elem.logical_min, elem.logical_max, true),
                    );
                }
                USAGE_RX => {
                    axes.insert(
                        "gamepad_rx".into(),
                        normalize_stick(elem.value, elem.logical_min, elem.logical_max, false),
                    );
                }
                USAGE_RY => {
                    axes.insert(
                        "gamepad_ry".into(),
                        normalize_stick(elem.value, elem.logical_min, elem.logical_max, true),
                    );
                }
                USAGE_Z => {
                    if has_rx_ry {
                        if !has_sim_triggers {
                            axes.insert(
                                "gamepad_lt".into(),
                                normalize_trigger(elem.value, elem.logical_min, elem.logical_max),
                            );
                        }
                    } else {
                        axes.insert(
                            "gamepad_rx".into(),
                            normalize_stick(elem.value, elem.logical_min, elem.logical_max, false),
                        );
                    }
                }
                USAGE_RZ => {
                    if has_rx_ry {
                        if !has_sim_triggers {
                            axes.insert(
                                "gamepad_rt".into(),
                                normalize_trigger(elem.value, elem.logical_min, elem.logical_max),
                            );
                        }
                    } else {
                        axes.insert(
                            "gamepad_ry".into(),
                            normalize_stick(elem.value, elem.logical_min, elem.logical_max, true),
                        );
                    }
                }
                USAGE_HAT_SWITCH => {
                    apply_hat_switch(buttons, elem.value, elem.logical_min, elem.logical_max);
                }
                USAGE_DPAD_UP if elem.value != 0 => {
                    buttons.insert("GamepadDPadUp".into());
                }
                USAGE_DPAD_DOWN if elem.value != 0 => {
                    buttons.insert("GamepadDPadDown".into());
                }
                USAGE_DPAD_RIGHT if elem.value != 0 => {
                    buttons.insert("GamepadDPadRight".into());
                }
                USAGE_DPAD_LEFT if elem.value != 0 => {
                    buttons.insert("GamepadDPadLeft".into());
                }
                _ => {}
            },
            PAGE_SIMULATION => match elem.usage {
                USAGE_BRAKE => {
                    axes.insert(
                        "gamepad_lt".into(),
                        normalize_trigger(elem.value, elem.logical_min, elem.logical_max),
                    );
                }
                USAGE_ACCELERATOR => {
                    axes.insert(
                        "gamepad_rt".into(),
                        normalize_trigger(elem.value, elem.logical_min, elem.logical_max),
                    );
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::c_void;

    use super::{ElementReading, PAGE_GENERIC_DESKTOP, Snapshot, is_mapped_usage};

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFNumberRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFSetRef = *const c_void;
    type CFIndex = isize;
    type CFStringEncoding = u32;
    type CFNumberType = CFIndex;

    type IOReturn = i32;
    type IOOptionBits = u32;
    type IOHIDManagerRef = *mut c_void;
    type IOHIDDeviceRef = *mut c_void;
    type IOHIDElementRef = *mut c_void;
    type IOHIDValueRef = *mut c_void;
    type IOHIDElementType = u32;

    const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: CFNumberType = 3;

    const K_IO_RETURN_SUCCESS: IOReturn = 0;
    const K_IO_RETURN_NO_DEVICE: IOReturn = 0xE000_02C0_u32 as i32;
    const K_IO_RETURN_NOT_OPEN: IOReturn = 0xE000_02CD_u32 as i32;
    const K_IO_RETURN_OFFLINE: IOReturn = 0xE000_02D7_u32 as i32;
    const K_IO_RETURN_NOT_ATTACHED: IOReturn = 0xE000_02D9_u32 as i32;
    const K_IO_RETURN_ABORTED: IOReturn = 0xE000_02EB_u32 as i32;
    const K_IO_RETURN_NOT_RESPONDING: IOReturn = 0xE000_02ED_u32 as i32;

    const K_IO_HID_OPTIONS_TYPE_NONE: IOOptionBits = 0;

    const K_IO_HID_ELEMENT_TYPE_INPUT_MISC: IOHIDElementType = 1;
    const K_IO_HID_ELEMENT_TYPE_INPUT_BUTTON: IOHIDElementType = 2;
    const K_IO_HID_ELEMENT_TYPE_INPUT_AXIS: IOHIDElementType = 3;

    const USAGE_JOYSTICK: i32 = 0x04;
    const USAGE_GAMEPAD: i32 = 0x05;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        #[link_name = "kCFTypeDictionaryKeyCallBacks"]
        static CF_TYPE_DICTIONARY_KEY_CALLBACKS: u8;
        #[link_name = "kCFTypeDictionaryValueCallBacks"]
        static CF_TYPE_DICTIONARY_VALUE_CALLBACKS: u8;
        #[link_name = "kCFTypeArrayCallBacks"]
        static CF_TYPE_ARRAY_CALLBACKS: u8;

        fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);

        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: CFStringEncoding,
            is_external_representation: u8,
        ) -> CFStringRef;

        fn CFNumberCreate(
            allocator: CFAllocatorRef,
            the_type: CFNumberType,
            value_ptr: *const c_void,
        ) -> CFNumberRef;

        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;

        fn CFArrayCreate(
            allocator: CFAllocatorRef,
            values: *const *const c_void,
            num_values: CFIndex,
            callbacks: *const c_void,
        ) -> CFArrayRef;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;

        fn CFSetGetCount(the_set: CFSetRef) -> CFIndex;
        fn CFSetGetValues(the_set: CFSetRef, values: *mut *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOHIDManagerCreate(allocator: CFAllocatorRef, options: IOOptionBits) -> IOHIDManagerRef;
        fn IOHIDManagerSetDeviceMatchingMultiple(manager: IOHIDManagerRef, multiple: CFArrayRef);
        fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: IOOptionBits) -> IOReturn;
        fn IOHIDManagerClose(manager: IOHIDManagerRef, options: IOOptionBits) -> IOReturn;
        fn IOHIDManagerCopyDevices(manager: IOHIDManagerRef) -> CFSetRef;

        fn IOHIDDeviceCopyMatchingElements(
            device: IOHIDDeviceRef,
            matching: CFDictionaryRef,
            options: IOOptionBits,
        ) -> CFArrayRef;
        fn IOHIDDeviceGetValue(
            device: IOHIDDeviceRef,
            element: IOHIDElementRef,
            p_value: *mut IOHIDValueRef,
        ) -> IOReturn;

        fn IOHIDElementGetType(element: IOHIDElementRef) -> IOHIDElementType;
        fn IOHIDElementGetUsagePage(element: IOHIDElementRef) -> u32;
        fn IOHIDElementGetUsage(element: IOHIDElementRef) -> u32;
        fn IOHIDElementGetLogicalMin(element: IOHIDElementRef) -> CFIndex;
        fn IOHIDElementGetLogicalMax(element: IOHIDElementRef) -> CFIndex;

        fn IOHIDValueGetIntegerValue(value: IOHIDValueRef) -> CFIndex;
    }

    struct CfRef(std::ptr::NonNull<c_void>);

    impl CfRef {
        fn new(ptr: CFTypeRef) -> Option<Self> {
            std::ptr::NonNull::new(ptr.cast_mut()).map(Self)
        }

        fn retain(ptr: CFTypeRef) -> Option<Self> {
            let non_null = std::ptr::NonNull::new(ptr.cast_mut())?;
            // SAFETY: `non_null` is a non-null CoreFoundation object pointer.
            unsafe {
                CFRetain(non_null.as_ptr().cast_const());
            }
            Some(Self(non_null))
        }

        fn as_ptr(&self) -> CFTypeRef {
            self.0.as_ptr().cast_const()
        }
    }

    impl Drop for CfRef {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a non-null owned CoreFoundation reference.
            unsafe {
                CFRelease(self.0.as_ptr().cast_const());
            }
        }
    }

    struct HidManager {
        raw: IOHIDManagerRef,
        opened: bool,
    }

    impl Drop for HidManager {
        fn drop(&mut self) {
            if self.opened {
                // SAFETY: `self.raw` was previously opened with `IOHIDManagerOpen`.
                let _ = unsafe { IOHIDManagerClose(self.raw, K_IO_HID_OPTIONS_TYPE_NONE) };
            }
            // SAFETY: `self.raw` is a non-null owned `IOHIDManagerRef`.
            unsafe {
                CFRelease(self.raw.cast_const());
            }
        }
    }

    struct CachedElement {
        raw: CfRef,
        usage_page: u32,
        usage: u32,
        logical_min: i64,
        logical_max: i64,
    }

    struct OpenDevice {
        device_id: u64,
        device: CfRef,
        elements: Vec<CachedElement>,
    }

    /// Owns an opened `IOHIDManager` and one selected HID controller handle.
    pub(crate) struct HidBackend {
        // Declared before `_manager` so retained elements and the device are
        // released before `IOHIDManagerClose` and `CFRelease(manager)`.
        device: OpenDevice,
        _manager: HidManager,
    }

    impl std::fmt::Debug for HidBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("HidBackend")
                .field("device_id", &self.device.device_id)
                .field("elements", &self.device.elements.len())
                .finish()
        }
    }

    fn cf_string(text: &str) -> Option<CfRef> {
        // SAFETY: `text` provides `text.len()` valid UTF-8 bytes for the duration of the call.
        let ptr = unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                text.as_ptr(),
                text.len() as CFIndex,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        CfRef::new(ptr)
    }

    fn cf_number_i32(value: i32) -> Option<CfRef> {
        // SAFETY: `&value` points to an initialized `i32` matching `kCFNumberSInt32Type`.
        let ptr = unsafe {
            CFNumberCreate(
                std::ptr::null(),
                K_CF_NUMBER_SINT32_TYPE,
                std::ptr::from_ref(&value).cast(),
            )
        };
        CfRef::new(ptr)
    }

    fn matching_dict(usage_page: i32, usage: i32) -> Option<CfRef> {
        let page_key = cf_string("DeviceUsagePage")?;
        let usage_key = cf_string("DeviceUsage")?;
        let page_val = cf_number_i32(usage_page)?;
        let usage_val = cf_number_i32(usage)?;
        let keys = [page_key.as_ptr(), usage_key.as_ptr()];
        let values = [page_val.as_ptr(), usage_val.as_ptr()];
        // SAFETY: `keys` and `values` hold 2 valid `CFTypeRef` entries, and the standard
        // `CFType` callbacks retain them inside the returned dictionary.
        let dict = unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as CFIndex,
                (&raw const CF_TYPE_DICTIONARY_KEY_CALLBACKS).cast(),
                (&raw const CF_TYPE_DICTIONARY_VALUE_CALLBACKS).cast(),
            )
        };
        CfRef::new(dict)
    }

    fn matching_array() -> Option<CfRef> {
        let joystick = matching_dict(PAGE_GENERIC_DESKTOP as i32, USAGE_JOYSTICK)?;
        let gamepad = matching_dict(PAGE_GENERIC_DESKTOP as i32, USAGE_GAMEPAD)?;
        let items = [joystick.as_ptr(), gamepad.as_ptr()];
        // SAFETY: `items` holds 2 valid `CFDictionaryRef` entries, and the standard
        // `CFType` array callbacks retain them inside the returned array.
        let array = unsafe {
            CFArrayCreate(
                std::ptr::null(),
                items.as_ptr(),
                items.len() as CFIndex,
                (&raw const CF_TYPE_ARRAY_CALLBACKS).cast(),
            )
        };
        CfRef::new(array)
    }

    fn is_disconnect_status(status: IOReturn) -> bool {
        matches!(
            status,
            K_IO_RETURN_NO_DEVICE
                | K_IO_RETURN_NOT_OPEN
                | K_IO_RETURN_OFFLINE
                | K_IO_RETURN_NOT_ATTACHED
                | K_IO_RETURN_ABORTED
                | K_IO_RETURN_NOT_RESPONDING
        )
    }

    impl HidBackend {
        pub(crate) fn open() -> Option<Self> {
            // SAFETY: Default allocator (`NULL`) and `kIOHIDOptionsTypeNone` are always valid.
            let raw_manager =
                unsafe { IOHIDManagerCreate(std::ptr::null(), K_IO_HID_OPTIONS_TYPE_NONE) };
            if raw_manager.is_null() {
                return None;
            }
            let mut manager = HidManager {
                raw: raw_manager,
                opened: false,
            };

            let matching = matching_array()?;
            // SAFETY: `manager.raw` is a valid `IOHIDManagerRef` and `matching` is a valid `CFArrayRef`.
            unsafe {
                IOHIDManagerSetDeviceMatchingMultiple(manager.raw, matching.as_ptr());
            }

            // SAFETY: `manager.raw` is a valid `IOHIDManagerRef` configured for non-seizing access.
            if unsafe { IOHIDManagerOpen(manager.raw, K_IO_HID_OPTIONS_TYPE_NONE) }
                != K_IO_RETURN_SUCCESS
            {
                return None;
            }
            manager.opened = true;

            // SAFETY: `manager.raw` is an opened `IOHIDManagerRef`. `CopyDevices` may return `NULL`.
            let devices_set = CfRef::new(unsafe { IOHIDManagerCopyDevices(manager.raw) })?;
            // SAFETY: `devices_set` is a valid non-null `CFSetRef`.
            let count = unsafe { CFSetGetCount(devices_set.as_ptr()) };
            if count <= 0 {
                return None;
            }

            let mut raw_devices = vec![std::ptr::null(); count as usize];
            // SAFETY: `raw_devices` has space for `count` pointers returned by `CFSetGetCount`.
            unsafe {
                CFSetGetValues(devices_set.as_ptr(), raw_devices.as_mut_ptr());
            }
            raw_devices.sort_unstable_by_key(|ptr| ptr.addr());

            for raw_device in raw_devices {
                if raw_device.is_null() {
                    continue;
                }
                let device_ref = raw_device.cast_mut();
                // SAFETY: `device_ref` is a valid `IOHIDDeviceRef` borrowed from `devices_set`.
                let Some(elements_array) = CfRef::new(unsafe {
                    IOHIDDeviceCopyMatchingElements(
                        device_ref,
                        std::ptr::null(),
                        K_IO_HID_OPTIONS_TYPE_NONE,
                    )
                }) else {
                    continue;
                };
                // SAFETY: `elements_array` is a valid non-null `CFArrayRef`.
                let elem_count = unsafe { CFArrayGetCount(elements_array.as_ptr()) };
                let mut elements = Vec::new();
                for idx in 0..elem_count {
                    // SAFETY: `idx` is within `0..elem_count` for `elements_array`.
                    let elem_ptr = unsafe { CFArrayGetValueAtIndex(elements_array.as_ptr(), idx) };
                    if elem_ptr.is_null() {
                        continue;
                    }
                    let elem_ref = elem_ptr.cast_mut();
                    // SAFETY: `elem_ref` is a valid `IOHIDElementRef` borrowed from `elements_array`.
                    let elem_type = unsafe { IOHIDElementGetType(elem_ref) };
                    if !matches!(
                        elem_type,
                        K_IO_HID_ELEMENT_TYPE_INPUT_MISC
                            | K_IO_HID_ELEMENT_TYPE_INPUT_BUTTON
                            | K_IO_HID_ELEMENT_TYPE_INPUT_AXIS
                    ) {
                        continue;
                    }
                    // SAFETY: `elem_ref` is a valid `IOHIDElementRef`.
                    let (usage_page, usage, logical_min, logical_max) = unsafe {
                        (
                            IOHIDElementGetUsagePage(elem_ref),
                            IOHIDElementGetUsage(elem_ref),
                            IOHIDElementGetLogicalMin(elem_ref) as i64,
                            IOHIDElementGetLogicalMax(elem_ref) as i64,
                        )
                    };
                    if !is_mapped_usage(usage_page, usage) {
                        continue;
                    }
                    if let Some(retained) = CfRef::retain(elem_ptr) {
                        elements.push(CachedElement {
                            raw: retained,
                            usage_page,
                            usage,
                            logical_min,
                            logical_max,
                        });
                    }
                }
                if elements.is_empty() {
                    continue;
                }
                let Some(retained_device) = CfRef::retain(raw_device) else {
                    continue;
                };
                return Some(Self {
                    device: OpenDevice {
                        device_id: raw_device.addr() as u64,
                        device: retained_device,
                        elements,
                    },
                    _manager: manager,
                });
            }

            None
        }

        pub(crate) fn read(&self, expected_id: Option<u64>) -> Option<Snapshot> {
            if let Some(expected) = expected_id
                && expected != self.device.device_id
            {
                return None;
            }
            let mut readings = Vec::with_capacity(self.device.elements.len());
            let mut any_ok = false;
            for elem in &self.device.elements {
                let mut value_ref: IOHIDValueRef = std::ptr::null_mut();
                // SAFETY: `self.device.device` and `elem.raw` are retained IOKit objects
                // owned while `_manager` remains open, and `value_ref` is a writable stack slot.
                let status = unsafe {
                    IOHIDDeviceGetValue(
                        self.device.device.as_ptr().cast_mut(),
                        elem.raw.as_ptr().cast_mut(),
                        &mut value_ref,
                    )
                };
                if is_disconnect_status(status) {
                    return None;
                }
                if status == K_IO_RETURN_SUCCESS {
                    any_ok = true;
                    if !value_ref.is_null() {
                        // SAFETY: `value_ref` is a non-null `IOHIDValueRef` borrowed from
                        // `IOHIDDeviceGetValue` (Get Rule, must not be released).
                        let raw = unsafe { IOHIDValueGetIntegerValue(value_ref) } as i64;
                        readings.push(ElementReading {
                            usage_page: elem.usage_page,
                            usage: elem.usage,
                            logical_min: elem.logical_min,
                            logical_max: elem.logical_max,
                            value: raw,
                        });
                    }
                }
            }
            if !any_ok {
                return None;
            }
            Some(Snapshot {
                device_id: self.device.device_id,
                elements: readings,
            })
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) use native::HidBackend;

#[cfg(test)]
mod tests {
    use super::*;

    fn button(usage: u32, pressed: bool) -> ElementReading {
        ElementReading {
            usage_page: PAGE_BUTTON,
            usage,
            logical_min: 0,
            logical_max: 1,
            value: i64::from(pressed),
        }
    }

    fn axis(usage_page: u32, usage: u32, min: i64, max: i64, value: i64) -> ElementReading {
        ElementReading {
            usage_page,
            usage,
            logical_min: min,
            logical_max: max,
            value,
        }
    }

    #[test]
    fn maps_every_standard_button_and_replaces_snapshots() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();

        for (usage, expected) in [
            (1, "GamepadSouth"),
            (2, "GamepadEast"),
            (3, "GamepadWest"),
            (4, "GamepadNorth"),
            (5, "GamepadLB"),
            (6, "GamepadRB"),
            (7, "GamepadBack"),
            (8, "GamepadStart"),
            (9, "GamepadHome"),
            (10, "GamepadL3"),
            (11, "GamepadR3"),
            (12, "GamepadDPadUp"),
            (13, "GamepadDPadDown"),
            (14, "GamepadDPadLeft"),
            (15, "GamepadDPadRight"),
        ] {
            pad.poll(&mut buttons, &mut axes, |_| {
                Some(Snapshot {
                    device_id: 1,
                    elements: vec![button(usage, true)],
                })
            });
            assert_eq!(buttons, BTreeSet::from([expected.into()]));
        }

        // Consumer page Home and Back usages used by Bluetooth gamepads.
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 1,
                elements: vec![
                    axis(PAGE_CONSUMER, USAGE_AC_HOME, 0, 1, 1),
                    axis(PAGE_CONSUMER, USAGE_AC_BACK, 0, 1, 1),
                ],
            })
        });
        assert_eq!(
            buttons,
            BTreeSet::from(["GamepadHome".into(), "GamepadBack".into()])
        );

        // Unmapped button usages and released controls clear previous state.
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 1,
                elements: vec![button(1, false), button(16, true)],
            })
        });
        assert!(buttons.is_empty());
    }

    #[test]
    fn maps_eight_way_hat_switch_diagonals_neutral_and_explicit_dpad() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();

        let cases: &[(i64, &[&str])] = &[
            (0, &["GamepadDPadUp"]),
            (1, &["GamepadDPadUp", "GamepadDPadRight"]),
            (2, &["GamepadDPadRight"]),
            (3, &["GamepadDPadDown", "GamepadDPadRight"]),
            (4, &["GamepadDPadDown"]),
            (5, &["GamepadDPadDown", "GamepadDPadLeft"]),
            (6, &["GamepadDPadLeft"]),
            (7, &["GamepadDPadUp", "GamepadDPadLeft"]),
            (8, &[]),
            (-1, &[]),
        ];

        for &(raw, expected) in cases {
            pad.poll(&mut buttons, &mut axes, |_| {
                Some(Snapshot {
                    device_id: 7,
                    elements: vec![axis(PAGE_GENERIC_DESKTOP, USAGE_HAT_SWITCH, 0, 7, raw)],
                })
            });
            let expected_set: BTreeSet<String> = expected.iter().map(|s| (*s).into()).collect();
            assert_eq!(buttons, expected_set, "hat value {raw} (0..=7)");
        }

        // Non-zero logical_min (1..=8 with 0 as null) is common on HID controllers.
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 7,
                elements: vec![axis(PAGE_GENERIC_DESKTOP, USAGE_HAT_SWITCH, 1, 8, 2)],
            })
        });
        assert_eq!(
            buttons,
            BTreeSet::from(["GamepadDPadUp".into(), "GamepadDPadRight".into()])
        );
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 7,
                elements: vec![axis(PAGE_GENERIC_DESKTOP, USAGE_HAT_SWITCH, 1, 8, 0)],
            })
        });
        assert!(buttons.is_empty());

        // 4-way hat switch (0..=3).
        for (raw, expected) in [
            (0, "GamepadDPadUp"),
            (1, "GamepadDPadRight"),
            (2, "GamepadDPadDown"),
            (3, "GamepadDPadLeft"),
        ] {
            pad.poll(&mut buttons, &mut axes, |_| {
                Some(Snapshot {
                    device_id: 7,
                    elements: vec![axis(PAGE_GENERIC_DESKTOP, USAGE_HAT_SWITCH, 0, 3, raw)],
                })
            });
            assert_eq!(buttons, BTreeSet::from([expected.into()]));
        }

        // Explicit Generic Desktop D-Pad usages 0x90..=0x93.
        for (usage, expected) in [
            (USAGE_DPAD_UP, "GamepadDPadUp"),
            (USAGE_DPAD_DOWN, "GamepadDPadDown"),
            (USAGE_DPAD_RIGHT, "GamepadDPadRight"),
            (USAGE_DPAD_LEFT, "GamepadDPadLeft"),
        ] {
            pad.poll(&mut buttons, &mut axes, |_| {
                Some(Snapshot {
                    device_id: 7,
                    elements: vec![axis(PAGE_GENERIC_DESKTOP, usage, 0, 1, 1)],
                })
            });
            assert_eq!(buttons, BTreeSet::from([expected.into()]));
        }
    }

    #[test]
    fn maps_sticks_with_deadzone_clamping_and_upward_positive_y() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();

        // Standard layout: X/Y left stick, Z/Rz right stick, Simulation Brake/Accelerator triggers.
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 3,
                elements: vec![
                    axis(PAGE_GENERIC_DESKTOP, USAGE_X, 0, 255, 0),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_Y, 0, 255, 0),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_Z, 0, 255, 130),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_RZ, 0, 255, 255),
                    axis(PAGE_SIMULATION, USAGE_BRAKE, 0, 1023, 0),
                    axis(PAGE_SIMULATION, USAGE_ACCELERATOR, 0, 1023, 1023),
                ],
            })
        });
        assert_eq!(axes["gamepad_lx"], -1.0);
        // HID Y=0 (top) inverts to +1.0 (upward-positive).
        assert_eq!(axes["gamepad_ly"], 1.0);
        // Within 0.15 deadzone around center.
        assert_eq!(axes["gamepad_rx"], 0.0);
        // HID Rz=255 (bottom) inverts to -1.0.
        assert_eq!(axes["gamepad_ry"], -1.0);
        assert_eq!(axes["gamepad_lt"], 0.0);
        assert_eq!(axes["gamepad_rt"], 1.0);

        // Out-of-range raw values clamp cleanly and deadzoned inverted Y is positive zero.
        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 3,
                elements: vec![
                    axis(PAGE_GENERIC_DESKTOP, USAGE_X, -32768, 32767, 50_000),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_Y, -32768, 32767, 0),
                    axis(PAGE_SIMULATION, USAGE_BRAKE, 0, 255, -50),
                    axis(PAGE_SIMULATION, USAGE_ACCELERATOR, 0, 255, 999),
                ],
            })
        });
        assert_eq!(axes["gamepad_lx"], 1.0);
        assert_eq!(axes["gamepad_ly"], 0.0);
        assert!(!axes["gamepad_ly"].is_sign_negative());
        assert_eq!(axes["gamepad_lt"], 0.0);
        assert_eq!(axes["gamepad_rt"], 1.0);
    }

    #[test]
    fn maps_secondary_z_rz_as_triggers_when_rx_ry_are_right_stick() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();

        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 9,
                elements: vec![
                    axis(PAGE_GENERIC_DESKTOP, USAGE_X, -100, 100, 50),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_Y, -100, 100, -50),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_RX, -100, 100, -100),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_RY, -100, 100, -100),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_Z, 0, 255, 128),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_RZ, 0, 255, 255),
                ],
            })
        });
        assert_eq!(axes["gamepad_lx"], 0.5);
        assert_eq!(axes["gamepad_ly"], 0.5);
        assert_eq!(axes["gamepad_rx"], -1.0);
        assert_eq!(axes["gamepad_ry"], 1.0);
        assert!((axes["gamepad_lt"] - (128.0 / 255.0)).abs() < 1e-6);
        assert_eq!(axes["gamepad_rt"], 1.0);
    }

    #[test]
    fn degenerate_min_max_bounds_produce_zero_without_nan() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();

        pad.poll(&mut buttons, &mut axes, |_| {
            Some(Snapshot {
                device_id: 11,
                elements: vec![
                    axis(PAGE_GENERIC_DESKTOP, USAGE_X, 42, 42, 42),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_Y, 100, 50, 75),
                    axis(PAGE_SIMULATION, USAGE_BRAKE, 0, 0, 0),
                    axis(PAGE_SIMULATION, USAGE_ACCELERATOR, 10, 5, 8),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_HAT_SWITCH, 3, 3, 3),
                ],
            })
        });
        assert!(buttons.is_empty());
        assert_eq!(axes["gamepad_lx"], 0.0);
        assert_eq!(axes["gamepad_ly"], 0.0);
        assert_eq!(axes["gamepad_lt"], 0.0);
        assert_eq!(axes["gamepad_rt"], 0.0);
        assert!(axes.values().all(|v| v.is_finite()));
    }

    #[test]
    fn hot_unplug_clears_state_and_reconnect_starts_clean() {
        let mut pad = Controller::default();
        let mut buttons = BTreeSet::new();
        let mut axes = BTreeMap::new();

        pad.poll(&mut buttons, &mut axes, |expected| {
            assert_eq!(expected, None);
            Some(Snapshot {
                device_id: 100,
                elements: vec![
                    button(1, true),
                    axis(PAGE_GENERIC_DESKTOP, USAGE_X, 0, 255, 255),
                ],
            })
        });
        assert_eq!(pad.device_id(), Some(100));
        assert!(buttons.contains("GamepadSouth"));
        assert_eq!(axes["gamepad_lx"], 1.0);

        // Disconnect returns None and clears all buttons, axes, and selected device.
        pad.poll(&mut buttons, &mut axes, |expected| {
            assert_eq!(expected, Some(100));
            None
        });
        assert_eq!(pad.device_id(), None);
        assert!(buttons.is_empty());
        assert!(axes.is_empty());

        // Subsequent disconnected poll remains empty and probes with None.
        pad.poll(&mut buttons, &mut axes, |expected| {
            assert_eq!(expected, None);
            None
        });
        assert_eq!(pad.device_id(), None);
        assert!(buttons.is_empty());
        assert!(axes.is_empty());

        // Reconnect picks up a new controller cleanly with no stale state.
        pad.poll(&mut buttons, &mut axes, |expected| {
            assert_eq!(expected, None);
            Some(Snapshot {
                device_id: 200,
                elements: vec![button(2, true)],
            })
        });
        assert_eq!(pad.device_id(), Some(200));
        assert_eq!(buttons, BTreeSet::from(["GamepadEast".into()]));
        assert!(axes.is_empty());
    }

    #[test]
    fn recognizes_mapped_and_unmapped_hid_usages() {
        assert!(is_mapped_usage(PAGE_BUTTON, 1));
        assert!(is_mapped_usage(PAGE_BUTTON, 15));
        assert!(!is_mapped_usage(PAGE_BUTTON, 0));
        assert!(!is_mapped_usage(PAGE_BUTTON, 16));
        assert!(is_mapped_usage(PAGE_GENERIC_DESKTOP, USAGE_X));
        assert!(is_mapped_usage(PAGE_GENERIC_DESKTOP, USAGE_HAT_SWITCH));
        assert!(is_mapped_usage(PAGE_GENERIC_DESKTOP, USAGE_DPAD_LEFT));
        assert!(!is_mapped_usage(PAGE_GENERIC_DESKTOP, 0x05));
        assert!(is_mapped_usage(PAGE_SIMULATION, USAGE_BRAKE));
        assert!(is_mapped_usage(PAGE_SIMULATION, USAGE_ACCELERATOR));
        assert!(!is_mapped_usage(PAGE_SIMULATION, 0x01));
        assert!(is_mapped_usage(PAGE_CONSUMER, USAGE_AC_HOME));
        assert!(is_mapped_usage(PAGE_CONSUMER, USAGE_AC_BACK));
        assert!(!is_mapped_usage(0xFF00, 0x01));
    }
}

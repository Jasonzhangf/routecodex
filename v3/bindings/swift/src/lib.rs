use std::{panic::catch_unwind, slice, str};

#[repr(C)]
pub struct Reply {
    status: i32,
    bytes: *const u8,
    len: usize,
}

/// # Safety
/// A non-null pointer must identify len readable, immutable bytes in one allocation.
#[no_mangle]
pub unsafe extern "C" fn appsdk_v1_decide_json(input: *const u8, len: usize) -> Reply {
    let decision = catch_unwind(|| {
        if input.is_null() || len > isize::MAX as usize {
            return None;
        }
        let request = str::from_utf8(unsafe { slice::from_raw_parts(input, len) }).ok()?;
        Some(appsdk_table_engine::decide_json(request))
    });
    let (status, text) = match decision {
        Ok(Some(Ok(plan))) => (0, plan),
        Ok(Some(Err(code))) => (1, code.to_owned()),
        Ok(None) => (2, "INVALID_BUFFER_OR_UTF8".into()),
        Err(_) => (2, "ENGINE_PANIC".into()),
    };
    let data = text.into_bytes().into_boxed_slice();
    Reply {
        status,
        len: data.len(),
        bytes: Box::into_raw(data).cast::<u8>(),
    }
}

/// # Safety
/// Pass an unchanged reply returned by this library exactly once, after all reads.
#[no_mangle]
pub unsafe extern "C" fn appsdk_v1_release(reply: Reply) {
    let ptr = std::ptr::slice_from_raw_parts_mut(reply.bytes.cast_mut(), reply.len);
    unsafe { drop(Box::from_raw(ptr)) };
}

// Only the core crate owns matching. Compare both presentations and reject invalid buffers.
#[cfg(test)]
mod tests {
    use super::*;
    use std::slice;

    #[test]
    fn matches_core() {
        for input in [
            r#"{"facts":{"id":1},"rules":[{"when":{"id":1},"plan":["你好",1e30]}]}"#,
            r#"{"facts":{},"rules":[]}"#,
            "",
        ] {
            let expected = appsdk_table_engine::decide_json(input);
            let reply = unsafe { appsdk_v1_decide_json(input.as_ptr(), input.len()) };
            assert_eq!(reply.status, i32::from(expected.is_err()));
            assert_eq!(
                unsafe { slice::from_raw_parts(reply.bytes, reply.len) },
                expected.as_deref().unwrap_or_else(|e| *e).as_bytes()
            );
            unsafe { appsdk_v1_release(reply) };
        }
        for ptr in [std::ptr::null(), &255u8] {
            let reply = unsafe { appsdk_v1_decide_json(ptr, 1) };
            assert_eq!(reply.status, 2);
            unsafe { appsdk_v1_release(reply) };
        }
    }
}

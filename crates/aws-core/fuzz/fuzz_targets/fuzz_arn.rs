#![no_main]
//! Any text as an ARN: no panic, and an ARN that is read is the text it was read from, field by field.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Some(a) = aws_core::arn::Arn::parse(text) {
        let whole = format!("arn:{}:{}:{}:{}:{}", a.partition, a.service, a.region, a.account, a.resource);
        assert_eq!(whole, text);
        assert_eq!(a.resource_parts().collect::<Vec<_>>().join(":"), a.resource);
        let _ = a.name();
    }
    let _ = aws_core::arn::last_part(text);
});

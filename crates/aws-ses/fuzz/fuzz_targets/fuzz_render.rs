#![no_main]
//! Any text as an SES template, rendered with a small fixed data set: no panic and no runaway, whatever the shape.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = aws_ses::render_template(text, r#"{"name":"Ann","items":[{"n":1},{"n":2}],"o":{"a":{"b":true}}}"#);
    }
});

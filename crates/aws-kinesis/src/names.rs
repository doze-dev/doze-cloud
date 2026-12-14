//! The stream a request names: by `StreamName`, or by the name inside an ARN.

use aws_wire::input::In;

/// The stream the request names: by `StreamName`, or by the name inside `StreamARN` or `ResourceARN`.
pub(crate) fn stream_name(r: &In<'_>) -> Option<String> {
    r.opt("StreamName")
        .map(str::to_owned)
        .or_else(|| r.opt("StreamARN").and_then(name_of_arn))
        .or_else(|| r.opt("ResourceARN").and_then(name_of_arn))
}

/// The stream name in a stream or consumer ARN (`arn:aws:kinesis:r:a:stream/NAME[/consumer/...]`).
pub(crate) fn name_of_arn(arn: &str) -> Option<String> {
    let rest = arn.split_once(":stream/")?.1;
    Some(rest.split('/').next()?.to_owned())
}

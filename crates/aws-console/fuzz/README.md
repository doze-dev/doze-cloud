# Fuzzing aws-console

Two targets:

- `origin`, the proof a write must carry (method, `Origin`, `Sec-Fetch-Site`, `Host`), over any text. Input is four lines:
  method, Origin, Sec-Fetch-Site, Host; an empty line is a header that was not sent.
- `eventstream`, the event-stream reader of a function's streamed answer: any bytes, split anywhere, never a panic, and what it
  reads in two pieces is what it reads in one.

The Lab's targets are in `crates/aws-lab/fuzz`, and the `User-Agent` label's in `crates/aws-core/fuzz`.

```
cd crates/aws-console/fuzz
cargo +nightly fuzz run origin corpus/origin seeds/origin -- -max_len=4096
cargo +nightly fuzz run eventstream corpus/eventstream seeds/eventstream -- -max_len=4096
```

The first directory is the fuzzer's own corpus (ignored by git); `seeds/` is read-only input and must come second.

# Fuzzing aws-lab

Two targets:

- `lab_glob`, the pattern language of a rule's resource list (`glob::fits`): any pattern against any name (the first line is
  the pattern, the rest the name) must agree with a plain table-driven match, and never panic.
- `lab_body`, the matcher of a rule's body as the console takes it (JSON, `matcher` member) made into a matcher
  (`Matcher::build`): never a panic, and no list is kept longer than it was given.

```
cd crates/aws-lab/fuzz
cargo +nightly fuzz run lab_glob corpus/lab_glob seeds/lab_glob -- -max_len=512
cargo +nightly fuzz run lab_body corpus/lab_body seeds/lab_body -- -max_len=4096
```

The first directory is the fuzzer's own corpus (ignored by git); `seeds/` is read-only input and must come second.

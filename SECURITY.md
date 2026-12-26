# Security

## Reporting a vulnerability

Report it privately, through GitHub: open this repository's **Security** tab and choose **Report a vulnerability**. Only
the maintainers see the report. We work out the fix with you there before anything is public, so please do not open an
issue or a pull request for it.

Tell us:

- the version (`doze-cloud --version`) or commit, and the operating system;
- the flags doze-cloud was started with, and the steps that show the problem;
- what somebody could do with it.

## What counts

doze-cloud runs on a developer's machine, so the reports that matter most are about someone else getting in or getting
something out:

- a request that gets past `--auth verify` or `--iam enforce` when it should have been stopped;
- a web page in the developer's browser reaching the console, or reading or removing data;
- a request that can crash the server, make it take memory without limit, or write outside its data folder;
- a password, key or secret in a log, in the console or in a file others can read.

Its open defaults are not vulnerabilities. With no flags it listens on `127.0.0.1` only, accepts any key, and logs what
IAM would refuse without refusing it; the console has no login. Lambda functions run as programs with your rights.
[docs/aws/permissions.md](docs/aws/permissions.md) says what is open and how to close it.

## Supported versions

Fixes go into the latest release. There are no long-term support branches.

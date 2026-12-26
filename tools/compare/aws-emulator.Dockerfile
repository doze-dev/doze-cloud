# AWS Emulator from AWS's own package, as its README installs it, with its telemetry off.
FROM public.ecr.aws/amazonlinux/amazonlinux:2023-minimal
RUN curl -fsSL "https://downloads.aws.com/aws-emulator/packages/aws-emulator/LTS/latest/aws-emulator-$(uname -m).rpm" -o /tmp/a.rpm && rpm -i /tmp/a.rpm && rm /tmp/a.rpm
ENV EMULATOR_BIND_ADDRESS=0.0.0.0 EMULATOR_TELEMETRY=off
ENTRYPOINT ["aws-emulator"]

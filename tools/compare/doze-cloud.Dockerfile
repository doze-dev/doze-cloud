# The release build of doze-cloud for this machine's architecture, beside this file as `doze-cloud`.
FROM debian:13-slim
RUN apt-get update -qq && apt-get install -qq -y --no-install-recommends python3 python3-boto3 nodejs >/dev/null
COPY doze-cloud /usr/local/bin/doze-cloud
WORKDIR /data
VOLUME /data
ENTRYPOINT ["doze-cloud", "aws"]

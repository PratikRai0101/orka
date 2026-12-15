FROM --platform=$BUILDPLATFORM golang:1.27.5-bookworm AS build-base
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY cmd cmd
COPY internal internal
COPY packages/server-core/migrations packages/server-core/migrations

FROM build-base AS build-oss
ARG VERSION=development
ARG TARGETOS
ARG TARGETARCH
RUN CGO_ENABLED=0 GOOS=${TARGETOS} GOARCH=${TARGETARCH} go build -trimpath -ldflags="-s -w -X github.com/whysosaket/orka-api/internal/server.Version=${VERSION} -X github.com/whysosaket/orka-api/internal/server.Edition=oss" -o /out/oss ./cmd/orka-server

FROM build-base AS build-managed
ARG VERSION=development
ARG TARGETOS
ARG TARGETARCH
RUN CGO_ENABLED=0 GOOS=${TARGETOS} GOARCH=${TARGETARCH} go build -tags orka_managed -trimpath -ldflags="-s -w -X github.com/whysosaket/orka-api/internal/server.Version=${VERSION} -X github.com/whysosaket/orka-api/internal/server.Edition=managed" -o /out/managed ./cmd/orka-server

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 1000 orka && useradd --uid 1000 --gid orka --no-create-home orka \
 && mkdir -p /app /data/blobs && chown orka:orka /data/blobs
WORKDIR /app
COPY LICENSE THIRD_PARTY_NOTICES.md GO_THIRD_PARTY_NOTICES.md ./
COPY licenses licenses
USER orka
EXPOSE 8080
CMD ["orka-server", "serve"]

FROM runtime AS managed
USER root
RUN install -d -m 700 -o orka -g orka /var/lib/orka-health
USER orka
COPY --from=build-managed /out/managed /usr/local/bin/orka-server

FROM runtime AS oss
COPY --from=build-oss /out/oss /usr/local/bin/orka-server
# An operator archive's upgrade installs this Caddyfile, and looks up the
# installed one in the list of shipped Caddyfiles before replacing it. A
# directory that COPY --chmod creates gets the files' mode, which the orka
# user couldn't enter, so the directory comes first.
USER root
RUN install -d -m 755 /usr/share/orka
USER orka
COPY --chmod=644 deploy/ec2/Caddyfile deploy/ec2/Caddyfile.shipped /usr/share/orka/

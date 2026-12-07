FROM node:22-bookworm AS admin-build
WORKDIR /src/admin
COPY admin/package.json admin/package-lock.json ./
RUN npm ci
COPY admin/ ./
RUN npm run build

FROM golang:1.25-bookworm AS server-build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" -o /out/savesync-server ./cmd/savesync-server

FROM debian:bookworm-slim
RUN groupadd --system --gid 10001 savesync \
    && useradd --system --uid 10001 --gid savesync --home /app --shell /usr/sbin/nologin savesync \
    && mkdir -p /data /app/admin/dist \
    && chown -R 10001:10001 /data /app
WORKDIR /app
COPY --from=server-build /out/savesync-server /app/savesync-server
COPY --from=admin-build /src/admin/dist/ /app/admin/dist/
ENV SAVESYNC_LISTEN=0.0.0.0:8787 \
    SAVESYNC_DATA_DIR=/data \
    SAVESYNC_DB_DSN=/data/savesync.db \
    SAVESYNC_CAS_DIR=/data/cas \
    SAVESYNC_ADMIN_DIR=/app/admin/dist \
    SAVESYNC_ADMIN_SECURE_COOKIE=true
USER 10001:10001
VOLUME ["/data"]
EXPOSE 8787
ENTRYPOINT ["/app/savesync-server"]

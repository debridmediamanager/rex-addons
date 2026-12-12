# Cross-build on the builder's native CPU, including on an ARM NAS.
FROM --platform=$BUILDPLATFORM golang:1.26-bookworm AS build
WORKDIR /src
COPY go.mod *.go ./
ARG TARGETARCH
RUN --mount=type=cache,target=/root/.cache/go-build CGO_ENABLED=0 GOOS=linux GOARCH=$TARGETARCH go build -trimpath -buildvcs=false -ldflags="-s -w" -o /helper .

FROM scratch
COPY --from=build /helper /rex-local-files
USER 65532:65532
ENTRYPOINT ["/rex-local-files"]

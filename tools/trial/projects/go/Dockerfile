# the Go toolchain the ledger builds and runs with
FROM golang:1.24-bookworm

WORKDIR /project

# warm the module and build caches in the image, so a world's first `go run` does not download and compile the
# dependencies from cold (a service has 30 seconds to open its port)
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN go build -o /dev/null ./cmd/web && go build -o /dev/null ./cmd/worker

# your live checkout is mounted here when the world runs

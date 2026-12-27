# the shared base: the Python image and uv, with no project code
FROM python:3.14-slim AS base
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage: it bakes the code in and installs only the locked runtime dependencies
FROM base AS prod
WORKDIR /app
# copy only the dependency files, so this layer caches until they change
COPY pyproject.toml uv.lock README.md ./
# --no-install-project: the project itself is not installed, only its dependencies
RUN uv sync --no-dev --frozen --no-install-project
COPY . .
# --no-sync: prod installed at build time and must not install anything at boot
# $PORT is the port Slipfork injects for the service, so the command follows the Forkfile
CMD ["sh", "-c", "uv run --no-sync uvicorn app:api --host 0.0.0.0 --port $PORT"]

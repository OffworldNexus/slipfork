# the shared base: Node with the pnpm the project pins, no project code
FROM node:22-slim AS base
RUN corepack enable

# dev mounts your live checkout at /project
FROM base AS dev
WORKDIR /project

# prod is the last stage: it bakes the code in and builds the server
FROM base AS prod
WORKDIR /app
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
RUN pnpm build
CMD ["node", "build"]

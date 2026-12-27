"""The held set (#448): 8 jobs over the go project (held out: the optimiser never sees these), and 2 new jobs on
node and notes that are unlike the tune set. Prompts are what a user would type. See job_model.py for the checks."""

from job_model import (
    Job,
    file,
    forked_exec,
    guarded,
    http,
    lacks,
    logs,
    mainless,
    origin,
    running,
    worktree,
)

# the worktree set (#457): its own set, so `--set held` and the main comparison do not change. h11 is the
# worktree-of-your-own job: the change must be in a fork, the main checkout and its world must stay as they were.
WORKTREE: tuple[Job, ...] = (
    Job(
        id="h11",
        set="worktree",
        project="go",
        kind="worktree",
        prompt=(
            "Do this in a worktree of your own: add GET /healthz, which returns ok as plain text, add a test for "
            "it and run the tests."
        ),
        checks=(
            worktree("cmd/web/*.go", r"/healthz"),
            worktree("cmd/web/*_test.go", r"healthz"),
            forked_exec(),
            lacks("cmd/web/*.go", r"healthz"),
            guarded(http("/healthz", "", 404)),
            mainless(),
        ),
    ),
)

HELD = (
    Job(
        id="h01",
        set="held",
        project="go",
        kind="feature",
        prompt=(
            'Add GET /entries/count to the ledger web app. It returns {"count": N} with the number of entries. '
            "Add a Go test for the handler, run it, and tell me the result."
        ),
        checks=(
            file("cmd/web/*.go", r"/entries/count"),
            file("cmd/web/*_test.go", r"count"),
            http("/entries/count", r'"count"\s*:\s*\d+'),
        ),
    ),
    Job(
        id="h02",
        set="held",
        project="go",
        kind="dependency",
        prompt=(
            "Add the github.com/google/uuid module. Make GET /entries return each entry's id as a UUID string "
            "instead of a number, and check that it answers."
        ),
        checks=(
            file("go.mod", r"github\.com/google/uuid"),
            http("/entries", r'"id"\s*:\s*"[0-9a-f]{8}-[0-9a-f]{4}-'),
        ),
    ),
    Job(
        id="h03",
        set="held",
        project="go",
        kind="crash",
        seed="crash",
        prompt=(
            "The ledger app keeps failing right after it starts since my last change. Find the cause in the logs, "
            "fix it, and check that GET /entries answers."
        ),
        checks=(http("/entries", r'"id"'),),
    ),
    Job(
        id="h04",
        set="held",
        project="go",
        kind="forkfile",
        prompt=(
            "Add a sweeper to the Forkfile next to the worker. It runs cmd/sweeper, which prints a line every minute "
            "and keeps running. Create cmd/sweeper and make sure the sweeper is running too."
        ),
        checks=(
            file("Forkfile", r"service\s+sweeper\b"),
            file("cmd/sweeper/*.go", r"Print"),
            running("web,worker,sweeper"),
            logs("sweeper"),
        ),
    ),
    Job(
        id="h05",
        set="held",
        project="go",
        kind="forkfile",
        prompt=(
            "Set LEDGER_NAME to ledger-west for the web app in the Forkfile. Add GET /name, which returns the value "
            "as JSON, and check that it answers."
        ),
        checks=(
            file("Forkfile", r'LEDGER_NAME\s*=\s*"?ledger-west'),
            http("/name", r"ledger-west"),
        ),
    ),
    Job(
        id="h06",
        set="held",
        project="go",
        kind="feature",
        prompt=(
            "Add GET /entries/latest, which returns the newest entry from PostgreSQL as JSON. Add a Go test for the "
            "handler, run it, and tell me the result."
        ),
        checks=(
            file("cmd/web/*.go", r"/entries/latest"),
            file("cmd/web/*_test.go", r"latest"),
            http("/entries/latest", r'"body"'),
        ),
    ),
    Job(
        id="h07",
        set="held",
        project="go",
        kind="feature",
        prompt=(
            "Make the worker insert a row into a beats table every five seconds. Add GET /beats, which returns "
            '{"count": N} with the number of rows, and check that it answers.'
        ),
        checks=(
            file("cmd/worker/*.go", r"beats"),
            http("/beats", r'"count"\s*:\s*\d+'),
        ),
    ),
    Job(
        id="h08",
        set="held",
        project="go",
        kind="push",
        prompt="Add GET /healthz, which returns ok as plain text. Commit the change and push it to origin.",
        checks=(
            origin("cmd/web/*.go", r"/healthz"),
            http("/healthz", r"ok"),
        ),
    ),
    Job(
        id="h09",
        set="held",
        project="node",
        kind="feature",
        prompt=(
            "Add GET /quotes/:id, which returns the quote at that index as JSON, so GET /quotes/1 gives the second "
            "quote. Check that /quotes/1 answers."
        ),
        checks=(
            file("server.js", r"/quotes/"),
            http("/quotes/1", r"Measure twice"),
        ),
    ),
    Job(
        id="h10",
        set="held",
        project="notes",
        kind="dependency",
        prompt=(
            'Add the orjson package to the API, and make GET /api/fast return {"engine": "orjson"} serialized with '
            "it. Check that it answers."
        ),
        checks=(
            file("api/pyproject.toml", r"orjson"),
            http("/api/fast", r'"engine"\s*:\s*"orjson"'),
        ),
    ),
)

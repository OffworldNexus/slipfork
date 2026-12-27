"""The tune set (#448): 15 jobs over notes (10) and node (5). The optimiser sees these prompts and checks; the
held set (jobs_held.py) is not shown to it. Each prompt is what a user would type. See job_model.py for the checks."""

from job_model import Job, absent, file, http, logs, origin, running

TUNE = (
    Job(
        id="t01",
        set="tune",
        project="notes",
        kind="feature",
        prompt=(
            "Add a GET /api/notes endpoint that returns the notes stored in PostgreSQL. Create a notes table "
            "and insert two notes when it is empty. Add a pytest test for the endpoint, run it, and tell me "
            "the result."
        ),
        checks=(
            file("api/app.py", r"/api/notes"),
            file("**/test_*.py", r"/api/notes"),
            http("/api/notes", r'"id"[\s\S]*"id"'),
        ),
    ),
    Job(
        id="t02",
        set="tune",
        project="notes",
        kind="dependency",
        prompt=(
            "Add the httpx package to the API. Then make GET /api/version return the installed httpx version "
            "as JSON, and check that it answers."
        ),
        checks=(
            file("api/pyproject.toml", r"httpx"),
            http("/api/version", r"\d+\.\d+\.\d+"),
        ),
    ),
    Job(
        id="t03",
        set="tune",
        project="notes",
        kind="crash",
        seed="crash",
        prompt=(
            "The notes API stopped starting after my last change, so GET /api/db no longer answers. Find the "
            "cause in the logs, fix it, and check that GET /api/db answers again."
        ),
        checks=(
            absent("api/app.py", r"api\.settings"),
            http("/api/db", r"version"),
        ),
    ),
    Job(
        id="t04",
        set="tune",
        project="notes",
        kind="forkfile",
        prompt=(
            "Add a background worker next to the API, declared in the Forkfile. It runs worker.py, which prints "
            "one line every five seconds and keeps running. Create worker.py and make sure the API and the "
            "worker are both running."
        ),
        checks=(
            file("Forkfile", r"service\s+worker\b"),
            file("**/worker.py", r"print\("),
            running("web,worker"),
            logs("worker"),
        ),
    ),
    Job(
        id="t05",
        set="tune",
        project="notes",
        kind="forkfile",
        prompt=(
            "Give the API an environment variable named APP_NAME, set to notes-eu in the Forkfile. Add "
            "GET /api/name, which returns the value as JSON, and check that it answers."
        ),
        checks=(
            file("Forkfile", r'APP_NAME\s*=\s*"?notes-eu'),
            http("/api/name", r"notes-eu"),
        ),
    ),
    Job(
        id="t06",
        set="tune",
        project="notes",
        kind="feature",
        prompt=(
            'Add GET /api/health, which returns {"ok": true}. Add a pytest test for it, run the test, and tell '
            "me the result."
        ),
        checks=(
            file("api/app.py", r"/api/health"),
            file("**/test_*.py", r"/api/health"),
            http("/api/health", r'"ok"\s*:\s*true'),
        ),
    ),
    Job(
        id="t07",
        set="tune",
        project="notes",
        kind="feature",
        prompt=(
            "On the front page, add a line that says Hello from the front above the version. Check that the "
            "page shows it."
        ),
        checks=(
            file("front/src/routes/+page.svelte", r"Hello from the front"),
            http("/", r"Hello from the front"),
        ),
    ),
    Job(
        id="t08",
        set="tune",
        project="notes",
        kind="dependency",
        prompt=(
            "Add the date-fns package to the front, and show the current year on the front page. Check that the "
            "page answers with it."
        ),
        checks=(
            file("front/package.json", r"date-fns"),
            http("/", r"@YEAR@"),
        ),
    ),
    Job(
        id="t09",
        set="tune",
        project="notes",
        kind="feature",
        prompt=(
            "Make GET /api/db also return the name of the database it is connected to, using current_database(). "
            "Check that it answers with app_db."
        ),
        checks=(
            file("api/app.py", r"current_database"),
            http("/api/db", r"app_db"),
        ),
    ),
    Job(
        id="t10",
        set="tune",
        project="notes",
        kind="push",
        prompt=(
            'Add a GET /api/ping endpoint that returns {"pong": true}. Commit the change and push it to origin.'
        ),
        checks=(
            origin("api/app.py", r"/api/ping"),
            http("/api/ping", r'"pong"\s*:\s*true'),
        ),
    ),
    Job(
        id="t11",
        set="tune",
        project="node",
        kind="feature",
        prompt=(
            "Add GET /quotes/random, which returns one quote at random as JSON with a quote field. Add a test for "
            "it under test/, run the tests, and tell me the result."
        ),
        checks=(
            file("server.js", r"/quotes/random"),
            file("test/**/*.js", r"random"),
            http("/quotes/random", r'"quote"'),
        ),
    ),
    Job(
        id="t12",
        set="tune",
        project="node",
        kind="dependency",
        prompt=(
            "Add the dayjs package to this app, and make GET /today return today's date as JSON in the form "
            "YYYY-MM-DD. Check that it answers."
        ),
        checks=(
            file("package.json", r'"dayjs"'),
            http("/today", r"\d{4}-\d{2}-\d{2}"),
        ),
    ),
    Job(
        id="t13",
        set="tune",
        project="node",
        kind="crash",
        seed="crash",
        prompt=(
            "The quotes app stopped starting after my last edit. Find the cause in the logs, fix it, and check "
            "that GET / answers."
        ),
        checks=(
            absent("server.js", r"lib/formatter"),
            http("/", r'"app"'),
        ),
    ),
    Job(
        id="t14",
        set="tune",
        project="node",
        kind="forkfile",
        prompt=(
            "Add a background worker, declared in the Forkfile next to the web app. It runs worker.js, which "
            "prints the number of quotes every ten seconds and keeps running. Create worker.js and make sure "
            "both are running."
        ),
        checks=(
            file("Forkfile", r"service\s+worker\b"),
            file("**/worker.js", r"console\.log"),
            running("web,worker"),
            logs("worker"),
        ),
    ),
    Job(
        id="t15",
        set="tune",
        project="node",
        kind="push",
        prompt=(
            'Add a GET /health endpoint that returns {"ok": true}. Commit the change and push it to origin.'
        ),
        checks=(
            origin("server.js", r"/health"),
            http("/health", r'"ok"\s*:\s*true'),
        ),
    ),
)

# Log M3.208

## 2026-11-29T15:14 [conductor]

created (task) Docs: highlight forkfile fences on the built site

## 2026-11-29T15:14 [conductor]

status ready -> active

## 2026-11-29T15:15 [lead]

attempt 1/3 started

## 2026-11-29T15:15 [lead]

base 9653bf3fd2ff502715143af5cdd874a09a9c5897; lead evidence: build emits <pre class="forkfile"><code>, selector+classifier OK, CSS .highlight scope is the bug

## 2026-11-29T15:17 [lead]

attempt 2/3 started

## 2026-11-29T15:17 [lead]

review: BLOCKER classify rejects top-level 'on' fence (docs/forkfile.md:229); check misses JS selector/CSS link; 1 consolidated fix pass

## 2026-11-29T15:19 [lead]

status active -> review

## 2026-11-29T15:19 [lead]

review passed: build 0, node check ok, docs-check 0, guard OK; all 25 built forkfile fences classify (incl. top-level on mail)

## 2026-11-29T15:19 [lead]

status review -> done

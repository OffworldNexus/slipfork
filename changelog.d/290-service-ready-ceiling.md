### Changed

- `slipfork up` now gives a service 30 s (was 10 s) to open its port, so a cold or loaded machine no longer fails a healthy uvicorn or vite boot; a service that exits is still reported at once, and a service that never binds now fails with `never opened :PORT within 30s (waited N.Ns)` (#290).

package main

import (
	"context"

	"github.com/jackc/pgx/v5/pgxpool"
)

// migrate creates the entries table and seeds two rows when the table is empty.
func migrate(ctx context.Context, pool *pgxpool.Pool) error {
	if _, err := pool.Exec(ctx, `CREATE TABLE IF NOT EXISTS entries (
		id SERIAL PRIMARY KEY,
		body TEXT NOT NULL
	)`); err != nil {
		return err
	}
	var n int
	if err := pool.QueryRow(ctx, "SELECT count(*) FROM entries").Scan(&n); err != nil {
		return err
	}
	if n == 0 {
		_, err := pool.Exec(ctx, "INSERT INTO entries (body) VALUES ('first entry'), ('second entry')")
		return err
	}
	return nil
}

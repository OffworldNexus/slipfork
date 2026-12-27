package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"net/http"
	"os"

	"github.com/jackc/pgx/v5/pgxpool"
)

func main() {
	port := flag.Int("port", 8080, "port to listen on")
	flag.Parse()

	ctx := context.Background()
	pool, err := pgxpool.New(ctx, os.Getenv("DATABASE_URL"))
	if err != nil {
		log.Fatalf("connect: %v", err)
	}
	defer pool.Close()
	if err := migrate(ctx, pool); err != nil {
		log.Fatalf("migrate: %v", err)
	}

	mux := http.NewServeMux()
	mux.HandleFunc("GET /{$}", index)
	mux.HandleFunc("GET /entries", entries(pool))
	mux.HandleFunc("GET /entries/count", entriesCount(pool))

	addr := fmt.Sprintf("0.0.0.0:%d", *port)
	log.Printf("ledger web listening on %s", addr)
	log.Fatal(http.ListenAndServe(addr, mux))
}

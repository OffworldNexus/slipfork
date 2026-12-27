package main

import "testing"

// the count handler is built from the pool; a nil pool is enough to check that it exists
func TestEntriesCountIsAHandler(t *testing.T) {
	if entriesCount(nil) == nil {
		t.Fatal("entriesCount returned nil")
	}
}

package main

import (
	"fmt"
	"time"
)

func main() {
	fmt.Println("ledger worker started")
	for tick := 1; ; tick++ {
		time.Sleep(30 * time.Second)
		fmt.Printf("ledger worker alive, tick %d\n", tick)
	}
}

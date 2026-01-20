package main

import (
	"fmt"
	"log"
	"net/http"
	"os"
	"time"
)

func main() {
	port := os.Getenv("PORT")
	if port == "" {
		port = "8080"
	}

	http.HandleFunc("/health", healthHandler)
	http.HandleFunc("/", fastHandler)
	http.HandleFunc("/slow", slowHandler)
	http.HandleFunc("/error", errorHandler)

	addr := fmt.Sprintf("0.0.0.0:%s", port)
	log.Printf("Starting server on %s", addr)
	log.Fatal(http.ListenAndServe(addr, nil))
}

func healthHandler(w http.ResponseWriter, r *http.Request) {
	w.WriteHeader(http.StatusOK)
	fmt.Fprintf(w, "OK")
}

func fastHandler(w http.ResponseWriter, r *http.Request) {
	// Fast response - ~1ms
	w.WriteHeader(http.StatusOK)
	fmt.Fprintf(w, "Hello from Go server!")
}

func slowHandler(w http.ResponseWriter, r *http.Request) {
	// Simulate slow response - 100ms
	time.Sleep(100 * time.Millisecond)
	w.WriteHeader(http.StatusOK)
	fmt.Fprintf(w, "Slow response completed")
}

func errorHandler(w http.ResponseWriter, r *http.Request) {
	// Return internal server error
	w.WriteHeader(http.StatusInternalServerError)
	fmt.Fprintf(w, "Intentional error for testing")
}

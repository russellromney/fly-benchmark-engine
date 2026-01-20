#!/usr/bin/env python3
"""
Toy HTTP server for fly-benchmark-engine integration testing.

This server implements the same endpoints as the Go test server:
- GET /health - Health check endpoint
- GET / - Fast response (~1ms)
- GET /slow - Slow response (100ms)
- GET /error - Returns 500 error

Deploy via:
  uv run python server.py --host 0.0.0.0 --port 8080
"""

import asyncio
import os
from typing import Dict

try:
    from fastapi import FastAPI, Response
    from fastapi.responses import PlainTextResponse
    import uvicorn
except ImportError:
    print("ERROR: FastAPI not installed. Run: uv pip install fastapi uvicorn")
    exit(1)

app = FastAPI(title="fly-bench Test Server", version="1.0.0")


@app.get("/health")
async def health() -> PlainTextResponse:
    """Health check endpoint - returns 200 OK."""
    return PlainTextResponse("OK")


@app.get("/")
async def fast() -> PlainTextResponse:
    """Fast response endpoint - ~1ms response time."""
    return PlainTextResponse("Hello from Python server!")


@app.get("/slow")
async def slow() -> PlainTextResponse:
    """Slow response endpoint - 100ms artificial delay."""
    await asyncio.sleep(0.1)  # 100ms delay
    return PlainTextResponse("Slow response completed")


@app.get("/error")
async def error(response: Response) -> PlainTextResponse:
    """Error endpoint - returns 500 Internal Server Error."""
    response.status_code = 500
    return PlainTextResponse("Intentional error for testing")


def main():
    """Run the server with uvicorn."""
    host = os.getenv("HOST", "0.0.0.0")
    port = int(os.getenv("PORT", "8080"))

    print(f"Starting Python test server on {host}:{port}")
    print("Endpoints:")
    print("  GET /health - Health check")
    print("  GET /       - Fast response")
    print("  GET /slow   - Slow response (100ms)")
    print("  GET /error  - Error response (500)")

    uvicorn.run(
        app,
        host=host,
        port=port,
        log_level="info",
    )


if __name__ == "__main__":
    main()

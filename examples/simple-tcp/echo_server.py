#!/usr/bin/env python3
"""
Simple TCP echo server for testing the TCP benchmark driver.
Echoes back whatever it receives, preserving newlines.
"""

import socket
import sys
import signal

def signal_handler(sig, frame):
    print("\nShutting down echo server...")
    sys.exit(0)

def main():
    host = '127.0.0.1'
    port = 9999

    if len(sys.argv) > 1:
        port = int(sys.argv[1])

    signal.signal(signal.SIGINT, signal_handler)

    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind((host, port))
    server.listen(10)

    print(f"Echo server listening on {host}:{port}")
    print("Press Ctrl+C to stop")

    while True:
        client, addr = server.accept()
        print(f"Connection from {addr}")

        try:
            while True:
                data = client.recv(1024)
                if not data:
                    break
                # Echo back the data
                client.send(data)
        except Exception as e:
            print(f"Error: {e}")
        finally:
            client.close()
            print(f"Connection from {addr} closed")

if __name__ == '__main__':
    main()

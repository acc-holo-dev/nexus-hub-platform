import select
import socket
import socketserver


class CommitRelay(socketserver.BaseRequestHandler):
    """Only for this disposable loopback cluster. Never log traffic."""
    def handle(self):
        with socket.create_connection(("127.0.0.1", self.server.pg_port)) as database:
            database.settimeout(None)
            while True:
                ready, _, _ = select.select([self.request, database], [], [], 30)
                if not ready:
                    return
                for source in ready:
                    data = source.recv(65536)
                    if not data:
                        return
                    if source is database:
                        # PostgreSQL CommandComplete, length 11, COMMIT plus NUL.
                        if self.server.armed.is_set() and b"C\x00\x00\x00\x0bCOMMIT\0" in data:
                            self.server.armed.clear()
                            self.server.dropped.set()
                            return
                        self.request.sendall(data)
                    else:
                        database.sendall(data)

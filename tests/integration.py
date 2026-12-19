#!/usr/bin/env python3
"""Black-box tests: start examples/hello and talk to it over real sockets.

    python3 tests/integration.py PATH_TO_HELLO
"""
import hashlib
import socket
import subprocess
import sys
import threading
import time
import unittest

PORT = 8080
BINARY = None


def connect():
    return socket.create_connection(("127.0.0.1", PORT), timeout=5)


def read_response(sock, head_only=False):
    """One response from the socket, as (status, headers, body)."""
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = sock.recv(65536)
        if not chunk:
            raise EOFError(data)
        data += chunk
    head, rest = data.split(b"\r\n\r\n", 1)
    lines = head.split(b"\r\n")
    status = int(lines[0].split()[1])
    headers = {}
    for line in lines[1:]:
        name, value = line.split(b": ", 1)
        headers[name.lower()] = value
    length = 0 if head_only else int(headers[b"content-length"])
    while len(rest) < length:
        chunk = sock.recv(65536)
        if not chunk:
            raise EOFError(rest)
        rest += chunk
    return status, headers, rest[:length], rest[length:]


def ask(raw, head_only=False):
    with connect() as sock:
        sock.sendall(raw)
        status, headers, body, _ = read_response(sock, head_only)
        return status, headers, body


def is_closed(sock):
    sock.settimeout(3)
    try:
        return sock.recv(1) == b""
    except (ConnectionResetError, BrokenPipeError):
        return True


class Server(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.process = subprocess.Popen([BINARY])
        for _ in range(100):
            try:
                connect().close()
                return
            except OSError:
                time.sleep(0.05)
        raise RuntimeError("the server did not start")

    @classmethod
    def tearDownClass(cls):
        cls.process.terminate()
        cls.process.wait()

    def tearDown(self):
        self.assertIsNone(self.process.poll(), "the server died")

    def test_plain_text(self):
        status, headers, body = ask(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        self.assertEqual(status, 200)
        self.assertEqual(body, b"Hello, World!")
        self.assertEqual(headers[b"content-type"], b"text/plain; charset=utf-8")
        self.assertEqual(headers[b"server"], b"venom")

    def test_json(self):
        status, headers, body = ask(b"GET /json HTTP/1.1\r\nHost: x\r\n\r\n")
        self.assertEqual((status, body), (200, b'{"message":"Hello, World!"}'))
        self.assertEqual(headers[b"content-type"], b"application/json")

    def test_date_is_current(self):
        from email.utils import parsedate_to_datetime
        _, headers, _ = ask(b"GET / HTTP/1.1\r\n\r\n")
        sent = parsedate_to_datetime(headers[b"date"].decode()).timestamp()
        self.assertLess(abs(time.time() - sent), 5)

    def test_param(self):
        _, _, body = ask(b"GET /users/42 HTTP/1.1\r\n\r\n")
        self.assertEqual(body, b'{"id":"42"}')

    def test_query_is_not_part_of_the_route(self):
        status, _, body = ask(b"GET /users/7?verbose=1 HTTP/1.1\r\n\r\n")
        self.assertEqual((status, body), (200, b'{"id":"7"}'))

    def test_not_found(self):
        status, _, body = ask(b"GET /nope HTTP/1.1\r\n\r\n")
        self.assertEqual((status, body), (404, b""))

    def test_wrong_method_is_not_found(self):
        status, _, _ = ask(b"DELETE / HTTP/1.1\r\n\r\n")
        self.assertEqual(status, 404)

    def test_echo(self):
        status, _, body = ask(b"POST /echo HTTP/1.1\r\nContent-Length: 5\r\n\r\nhello")
        self.assertEqual((status, body), (200, b"hello"))

    def test_head_has_no_body(self):
        with connect() as sock:
            sock.sendall(b"HEAD /json HTTP/1.1\r\n\r\nGET / HTTP/1.1\r\n\r\n")
            status, headers, _, rest = read_response(sock, head_only=True)
            self.assertEqual(status, 200)
            self.assertEqual(headers[b"content-length"], b"27")
            # The next bytes are the second response, not a body.
            while len(rest) < 9:
                rest += sock.recv(65536)
            self.assertTrue(rest.startswith(b"HTTP/1.1 "))

    def test_keep_alive(self):
        with connect() as sock:
            for i in range(200):
                sock.sendall(b"GET /users/%d HTTP/1.1\r\n\r\n" % i)
                status, _, body, rest = read_response(sock)
                self.assertEqual((status, body, rest), (200, b'{"id":"%d"}' % i, b""))

    def test_pipelining_keeps_order(self):
        count = 500
        with connect() as sock:
            sock.sendall(b"".join(b"GET /users/%d HTTP/1.1\r\n\r\n" % i for i in range(count)))
            rest = b""
            for i in range(count):
                while rest.count(b"\r\n\r\n") < 1 or not rest.split(b"\r\n\r\n", 1)[1]:
                    rest += sock.recv(65536)
                head, rest = rest.split(b"\r\n\r\n", 1)
                expected = b'{"id":"%d"}' % i
                while len(rest) < len(expected):
                    rest += sock.recv(65536)
                self.assertEqual(rest[:len(expected)], expected)
                rest = rest[len(expected):]

    def test_request_split_across_packets(self):
        raw = b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\n0123456789"
        with connect() as sock:
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            for byte in raw:
                sock.sendall(bytes([byte]))
                time.sleep(0.002)
            status, _, body, _ = read_response(sock)
            self.assertEqual((status, body), (200, b"0123456789"))

    def test_connection_close(self):
        with connect() as sock:
            sock.sendall(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n")
            status, _, body, _ = read_response(sock)
            self.assertEqual((status, body), (200, b"Hello, World!"))
            self.assertTrue(is_closed(sock))

    def test_http_1_0_closes(self):
        with connect() as sock:
            sock.sendall(b"GET / HTTP/1.0\r\n\r\n")
            self.assertEqual(read_response(sock)[0], 200)
            self.assertTrue(is_closed(sock))

    def test_nothing_is_answered_after_close(self):
        with connect() as sock:
            sock.sendall(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\nGET /json HTTP/1.1\r\n\r\n")
            _, _, _, rest = read_response(sock)
            self.assertEqual(rest, b"")
            self.assertTrue(is_closed(sock))

    def test_garbage_gets_400(self):
        for raw in (b"BLAH\r\n\r\n", b"GET / HTTP/9.9\r\n\r\n", b"GET / HTTP/1.1\r\nbroken\r\n\r\n",
                    b"\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09", b"POST / HTTP/1.1\r\nContent-Length: x\r\n\r\n"):
            with connect() as sock:
                sock.sendall(raw)
                self.assertEqual(read_response(sock)[0], 400, raw)
                self.assertTrue(is_closed(sock))

    def test_chunked_is_refused(self):
        status, _, _ = ask(b"POST /echo HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n")
        self.assertEqual(status, 400)

    def test_large_body_round_trips(self):
        payload = bytes(i * 31 % 251 for i in range(900_000))
        with connect() as sock:
            sock.sendall(b"POST /echo HTTP/1.1\r\nContent-Length: %d\r\n\r\n" % len(payload) + payload)
            status, _, body, _ = read_response(sock)
            self.assertEqual(status, 200)
            self.assertEqual(hashlib.sha256(body).digest(), hashlib.sha256(payload).digest())

    def test_body_over_the_limit_is_refused(self):
        with connect() as sock:
            sock.sendall(b"POST /echo HTTP/1.1\r\nContent-Length: 2000000\r\n\r\n")
            self.assertEqual(read_response(sock)[0], 400)

    def test_huge_header_is_refused(self):
        with connect() as sock:
            try:
                sock.sendall(b"GET / HTTP/1.1\r\nX: " + b"a" * 3_000_000)
            except (BrokenPipeError, ConnectionResetError):
                return
            try:
                self.assertIn(read_response(sock)[0], (400, 431))
            except (EOFError, ConnectionResetError):
                pass

    def test_client_that_never_reads(self):
        """A reader that stalls must not block the others or grow without bound."""
        stalled = connect()
        stalled.sendall(b"GET /json HTTP/1.1\r\n\r\n" * 20_000)
        time.sleep(0.2)
        self.assertEqual(ask(b"GET / HTTP/1.1\r\n\r\n")[0], 200)
        stalled.close()

    def test_slow_reader_gets_every_response(self):
        """The server pauses on a full socket and resumes when it drains."""
        count = 30_000
        with connect() as sock:
            sender = threading.Thread(target=sock.sendall, args=(b"GET /json HTTP/1.1\r\n\r\n" * count,))
            sender.start()
            time.sleep(0.3)
            received = b""
            sock.settimeout(10)
            wanted = None
            while wanted is None or len(received) < wanted:
                chunk = sock.recv(1 << 20)
                self.assertTrue(chunk)
                received += chunk
                if wanted is None and b'World!"}' in received:
                    wanted = (received.index(b'World!"}') + 8) * count
            sender.join()
            self.assertEqual(received.count(b"HTTP/1.1 200 OK\r\n"), count)

    def test_abrupt_disconnects(self):
        for _ in range(200):
            sock = connect()
            sock.sendall(b"GET / HTTP/1.1\r\nHost")
            sock.close()
        self.assertEqual(ask(b"GET / HTTP/1.1\r\n\r\n")[0], 200)

    def test_many_clients_at_once(self):
        failures = []

        def client(number):
            try:
                with connect() as sock:
                    for i in range(50):
                        sock.sendall(b"GET /users/%d-%d HTTP/1.1\r\n\r\n" % (number, i))
                        _, _, body, _ = read_response(sock)
                        if body != b'{"id":"%d-%d"}' % (number, i):
                            failures.append(body)
            except Exception as error:  # noqa: BLE001
                failures.append(error)

        threads = [threading.Thread(target=client, args=(n,)) for n in range(64)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(failures, [])


if __name__ == "__main__":
    BINARY = sys.argv.pop(1)
    unittest.main(verbosity=1)

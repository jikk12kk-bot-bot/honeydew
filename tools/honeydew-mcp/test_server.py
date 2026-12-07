import json
import os
import socket
import threading
import unittest
from unittest.mock import patch

import server

TOKEN = "a" * 32


def fake_app(answer):
    """A one-request Honeydew on a free port: (port, the requests it got, its thread)."""
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(1)
    received = []

    def serve():
        conn, _ = listener.accept()
        with conn:
            data = b""
            while chunk := conn.recv(4096):
                data += chunk
            received.append(json.loads(data))
            conn.sendall(json.dumps(answer).encode())
        listener.close()

    thread = threading.Thread(target=serve)
    thread.start()
    return listener.getsockname()[1], received, thread


def environment(port):
    return patch.dict(os.environ, {"HONEYDEW_CONTROL_TOKEN": TOKEN, "HONEYDEW_CONTROL_PORT": str(port)})


class McpTests(unittest.TestCase):
    def test_messages_go_to_the_app_as_they_are(self):
        reply = {"jsonrpc": "2.0", "id": 1, "result": {"tools": [{"name": "get_song"}]}}
        port, received, thread = fake_app(reply)
        message = {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}
        with environment(port):
            answer = server.handle(message)
        thread.join(timeout=3)
        self.assertEqual(answer, reply)
        self.assertEqual(received[0], {"token": TOKEN, "action": "mcp", "message": message})

    def test_a_notification_gets_no_answer(self):
        port, received, thread = fake_app(None)
        with environment(port):
            answer = server.handle({"jsonrpc": "2.0", "method": "notifications/initialized"})
        thread.join(timeout=3)
        self.assertIsNone(answer)
        self.assertEqual(received[0]["action"], "mcp")

    def test_the_tools_and_version_are_the_apps(self):
        port, received, thread = fake_app({"result": {"tools": [{"name": "undo"}], "version": "0.0.23"}})
        with environment(port):
            listed = server.tools()
        thread.join(timeout=3)
        self.assertEqual(listed["version"], "0.0.23")
        self.assertEqual(received[0], {"token": TOKEN, "action": "tools"})

    def test_an_old_app_is_named(self):
        port, _, thread = fake_app({"error": "unknown action"})
        message = {"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                   "params": {"name": "get_song", "arguments": {}}}
        with environment(port):
            answer = server.handle(message)
        thread.join(timeout=3)
        self.assertTrue(answer["result"]["isError"])
        self.assertIn("0.0.23", answer["result"]["content"][0]["text"])

    def test_initialize_still_answers_while_honeydew_is_closed(self):
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        listener.close()
        message = {"jsonrpc": "2.0", "id": 0, "method": "initialize",
                   "params": {"protocolVersion": "2025-06-18"}}
        with environment(port):
            answer = server.handle(message)
        self.assertEqual(answer["result"]["serverInfo"]["name"], "honeydew")
        self.assertEqual(answer["result"]["protocolVersion"], "2025-06-18")
        with environment(port):
            listed = server.handle({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
        self.assertIn("error", listed)


if __name__ == "__main__":
    unittest.main()

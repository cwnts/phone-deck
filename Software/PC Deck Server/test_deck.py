"""Run: python3 -m unittest"""
import json
import threading
import unittest
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
from unittest.mock import patch

import deck


class FakeKeyboard:
    def __init__(self):
        self.events = []

    def write(self, _type, code, down):
        self.events.append((code, down))

    def syn(self):
        pass


class DeckTest(unittest.TestCase):
    def setUp(self):
        deck.Handler.token = "secret"
        deck.Handler.keyboard = self.keyboard = FakeKeyboard()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), deck.Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.rev = deck.load_deck()[0]["rev"]

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def request(self, method, path, body=None, cookie="deck=secret"):
        connection = HTTPConnection(*self.server.server_address, timeout=5)
        connection.request(method, path, body, {"Cookie": cookie} if cookie else {})
        response = connection.getresponse()
        data = response.read()
        connection.close()
        return response, data

    def press(self, **body):
        return self.request("POST", "/press", json.dumps(body))

    def test_unpaired_phone_gets_nothing(self):
        with patch("deck.press") as press:
            for cookie in (None, "deck=", "deck=wrong", "other=secret"):
                for method, path in (("GET", "/deck"), ("GET", "/stats"), ("GET", "/icon/0"), ("POST", "/press")):
                    self.assertEqual(self.request(method, path, "{}", cookie)[0].status, 401, (path, cookie))
        press.assert_not_called()

    def test_pairing(self):
        response, _ = self.request("GET", "/pair?t=wrong", cookie=None)
        self.assertEqual((response.status, response.getheader("Set-Cookie")), (403, None))
        response, _ = self.request("GET", "/pair?t=secret", cookie=None)
        self.assertEqual(response.status, 303)
        self.assertIn("deck=secret; ", response.getheader("Set-Cookie"))
        self.assertIsNone(self.request("GET", "/", cookie=None)[0].getheader("Set-Cookie"))

    def test_press_rejects_bad_requests(self):
        with patch("deck.press") as press:
            for bad in ({"id": -1}, {"id": 999}, {"id": "0"}, {"id": None}, {}):
                self.assertEqual(self.press(rev=self.rev, **bad)[0].status, 400, bad)
            self.assertEqual(self.press(rev="old", id=0)[0].status, 409)
            self.assertEqual(self.request("POST", "/press", "not json")[0].status, 400)
        press.assert_not_called()

    def test_app_button_launches_that_app(self):
        with patch("deck.subprocess.Popen") as popen:
            self.assertEqual(self.press(rev=self.rev, id=0)[0].status, 200)
        self.assertEqual(popen.call_args[0][0], ["kstart", "--application", "google-chrome"])

    def test_combo_releases_in_reverse(self):
        deck.press({"keys": ["ctrl+shift+m"]}, self.keyboard)
        self.assertEqual(self.keyboard.events, [(29, 1), (42, 1), (50, 1), (50, 0), (42, 0), (29, 0)])

    def test_unknown_key_is_named(self):
        with self.assertRaisesRegex(ValueError, "bogus"):
            deck.key_codes("ctrl+bogus")

    def test_stats_are_plausible(self):
        stats = json.loads(self.request("GET", "/stats")[1])
        self.assertTrue(0 <= stats["cpu"]["load"] <= 100)
        self.assertTrue(0 < stats["mem"]["used"] < stats["mem"]["total"])

    def test_rev_requires_pairing_and_matches_deck(self):
        self.assertEqual(self.request("GET", "/rev", cookie=None)[0].status, 401)
        response, data = self.request("GET", "/rev")
        self.assertEqual(response.status, 200)
        self.assertEqual(json.loads(data)["rev"], self.rev)

    def test_load_deck_cache_hits_and_refreshes_on_sig_change(self):
        first = deck.load_deck()
        second = deck.load_deck()
        self.assertIs(first, second)
        with deck.deck_lock:
            deck.deck_cache["sig"] = None
        refreshed = deck.load_deck()
        self.assertIsNot(first, refreshed)
        self.assertEqual(refreshed[0]["rev"], self.rev)


if __name__ == "__main__":
    unittest.main()

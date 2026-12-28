import json
import unittest

from api import lookup
from demo import CONTRACT, SEARCH_ONLY, Fixture, LocalIssues
from modules import Binding, MCP, Module, ModuleError


class ModuleTests(unittest.TestCase):
    def setUp(self):
        self.module = Module.load(CONTRACT)
        self.fixture = Fixture()

    def bind(self, exchange=None):
        return Binding(self.module, SEARCH_ONLY, MCP(exchange or self.fixture))

    def test_catalog(self):
        info = lookup("Issues.search", [self.module])
        self.assertEqual(list(info["types"]), ["Issue"])
        self.assertEqual(list(info["methods"]), ["Issues.search"])
        with self.assertRaisesRegex(ModuleError, "NameConflict"):
            lookup(None, [self.module, self.module])

    def test_provider_equivalence(self):
        local = Binding(self.module, SEARCH_ONLY, LocalIssues())
        self.assertEqual(local.call("search", query="tabs"), self.bind().call("search", query="tabs"))
        requests = self.fixture.requests
        self.assertEqual([r["method"] for r in requests], ["tools/list", "tools/list", "tools/call"])
        self.assertEqual(requests[-1]["params"]["name"], "search_issues")
        self.assertEqual(requests[-1]["params"]["arguments"], {"query": "tabs"})
        self.assertEqual(requests[1]["params"]["cursor"], "1")
        self.assertEqual(len({r["id"] for r in requests}), 3)
        for r in requests:
            self.assertEqual(r["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"], "2026-07-28")

    def test_deny_before_call(self):
        binding = self.bind()
        with self.assertRaisesRegex(ModuleError, "Denied"):
            binding.call("get", id=12)
        for params in [{}, {"query": 42}, {"query": "parser", "admin": True}]:
            with self.assertRaisesRegex(ModuleError, "InvalidShape"):
                binding.call("search", **params)
        self.assertEqual(len(self.fixture.requests), 2)

    def test_host_controls_routing_and_discovery(self):
        spec = json.loads(CONTRACT.read_text())
        spec["methods"]["search"]["target"] = "other_action"
        with self.assertRaisesRegex(ModuleError, "InvalidMethod"):
            Module(spec)
        bound = self.bind()
        self.assertEqual(list(lookup("Issues", [bound])["methods"]), ["Issues.search"])
        with self.assertRaises(KeyError):
            lookup("Issues.get", [bound])
        self.assertEqual(self.fixture.requests[-1]["method"], "tools/list")

    def test_scalar_field_constraints_are_checked(self):
        remote = self.fixture.tools[1]["outputSchema"]["items"]["properties"]
        remote["title"]["maxLength"] = 5
        with self.assertRaisesRegex(ModuleError, "SchemaMismatch"):
            self.bind()

    def test_invalid_contracts(self):
        from tempfile import TemporaryDirectory
        from pathlib import Path
        with TemporaryDirectory() as root:
            path = Path(root) / "bad.json"
            path.write_text('{"name":"X","name":"Y"}')
            with self.assertRaisesRegex(ModuleError, "DuplicateKey"):
                Module.load(path)
        for value in [None, 3, "NoSuchType", "Issue", "int" + "[]" * 40]:
            spec = json.loads(CONTRACT.read_text())
            spec["types"]["Issue"]["id"] = value
            with self.assertRaises(ModuleError):
                Module(spec)

    def test_provider_argument_named_method(self):
        spec = json.loads(CONTRACT.read_text())
        spec["methods"]["search"]["inputs"] = {"method": "string"}
        class Provider(LocalIssues):
            def invoke(self, target, args):
                return super().invoke(target, {"query": args["method"]})
        self.assertEqual(Binding(Module(spec), SEARCH_ONLY, Provider()).call(
            "search", method="tabs")[0]["id"], 12)

    def test_schema_drift(self):
        self.fixture.tools[1]["outputSchema"] = {"type": "string"}
        with self.assertRaisesRegex(ModuleError, "SchemaMismatch"):
            self.bind()

    def test_bad_cursor(self):
        def repeat(request):
            response = self.fixture(request)
            response["result"].update(tools=[], nextCursor="1")
            return response
        with self.assertRaisesRegex(ModuleError, "BadCursor"):
            self.bind(repeat)

    def test_result_validation(self):
        for invalid in [True, "12", 2**63]:
            def corrupt(request):
                response = self.fixture(request)
                if request["method"] == "tools/call":
                    response["result"]["structuredContent"][0]["id"] = invalid
                return response
            with self.assertRaisesRegex(ModuleError, r"InvalidShape: result\[0\].id"):
                self.bind(corrupt).call("search", query="parser")

    def test_error_families(self):
        for change, code in [
            ({"error": {"code": -32603, "message": "broken"}}, "RpcError"),
            ({"result": {"resultType": "input_required"}}, "InputRequired"),
            ({"result": {"resultType": "complete", "isError": True}}, "ToolFailed"),
            ({"result": {"resultType": "complete", "content": []}}, "MissingStructuredContent"),
        ]:
            def respond(request):
                if request["method"] == "tools/call":
                    return dict(change, id=request["id"], jsonrpc="2.0")
                return self.fixture(request)
            with self.assertRaisesRegex(ModuleError, code):
                self.bind(respond).call("search", query="parser")

    def test_no_retry(self):
        attempts = []
        def timeout(request):
            if request["method"] == "tools/call":
                attempts.append(request)
                raise TimeoutError()
            return self.fixture(request)
        with self.assertRaisesRegex(ModuleError, "TransportError"):
            self.bind(timeout).call("search", query="parser")
        self.assertEqual(len(attempts), 1)

#!/usr/bin/env python3
"""Synthetic-fixture tests for scripts/gen-lua-api.py.

Run: python3 scripts/test_gen_lua_api.py
No game data or script_bind checkout needed; fixtures imitate the
Doc-O-Matic page shape and both lua_dump_state shapes.
"""

import importlib.util
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "gen_lua_api", Path(__file__).parent / "gen-lua-api.py")
gen = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gen)


def page(syntax=None, params=()):
    body = ""
    if params:
        cells = "".join(
            f'<div class="Element243">\n{p}&#160;</div>' for p in params)
        body += f"<table>{cells}</table>"
    if syntax is not None:
        body += f'<p class="Element10">\nSyntax: {syntax}&#160;</p>'
    return f"<html><body>{body}</body></html>"


class ScriptBindTest(unittest.TestCase):
    def load(self, files):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, text in files.items():
                (root / name).write_text(text, encoding="utf-8")
            return {(e["table"], e["name"]): e
                    for e in gen.merge_entries(gen.load_script_bind(root))}

    def test_syntax_signature_and_rename(self):
        rows = self.load({
            "C_ScriptBindQuest__ActivateQuest@IFunctionHandler__.html":
                page("QuestSystem.ActivateQuest(string questId)"),
            "CScriptBindSystem__LogAlways@IFunctionHandler__.html":
                page("System.LogAlways(sText)"),
        })
        self.assertEqual(
            rows[("QuestSystem", "ActivateQuest")]["signature"],
            "QuestSystem.ActivateQuest(questId)")
        self.assertEqual(rows[("System", "LogAlways")]["signature"],
                         "System.LogAlways(sText)")

    def test_only_lua_binds_and_no_lifecycle(self):
        rows = self.load({
            "CScriptBindSystem__GetMemoryUsage@ICrySizer__.html":
                page("System.GetMemoryUsage()"),
            "CScriptBindSystem__Release.html": page("System.Release()"),
            "CScriptBindSystem__CScriptBindSystem@IFunctionHandler__.html":
                page("System.System()"),
            "!!MEMBERTYPE_Methods_CScriptBindSystem.html":
                page("System.Log(x)"),
            "CScriptBindSystem__Log@IFunctionHandler__.html":
                page("System.Log(message)"),
        })
        self.assertEqual(sorted(rows), [("System", "Log")])

    def test_object_instance_colon_and_optional_params(self):
        rows = self.load({
            "C_ScriptBindSoul__AddBuff@IFunctionHandler__.html":
                page("soul:AddBuff(string buff_id[, string perk_id])"),
            "C_ScriptBindSoul__HasPerk@IFunctionHandler__.html":
                page("Soul.HasPerk(perkId)"),
        })
        self.assertEqual(rows[("Soul", "AddBuff")]["signature"],
                         "soul:AddBuff(buff_id[, perk_id])")
        self.assertEqual(rows[("Soul", "HasPerk")]["signature"],
                         "soul:HasPerk(perkId)")

    def test_example_literals_fall_back_to_param_table(self):
        rows = self.load({
            "C_ScriptBindActor__AddBlood@IFunctionHandler__.html":
                page("actor:AddBlood(1, 'head')",
                     params=["float bloodDelta", "const char * zoneName"]),
        })
        self.assertEqual(rows[("Actor", "AddBlood")]["signature"],
                         "actor:AddBlood(bloodDelta, zoneName)")

    def test_no_syntax_uses_param_table_then_ellipsis(self):
        rows = self.load({
            "CScriptBindSystem__GetScreenFx@IFunctionHandler__.html":
                page(params=["pszEffectParam", "value"]),
            "C_ScriptBindShop__AcquireShop@IFunctionHandler__.html": page(),
        })
        self.assertEqual(rows[("System", "GetScreenFx")]["signature"],
                         "System.GetScreenFx(pszEffectParam, value)")
        self.assertEqual(rows[("Shops", "AcquireShop")]["signature"],
                         "Shops.AcquireShop(...)")

    def test_return_type_assignment_and_prose_tail(self):
        rows = self.load({
            "CScriptBindGame__IsLoading@IFunctionHandler__.html":
                page("local isLoading = Game.IsLoading();"),
            "CScriptBindEntity__GetWorldPos@IFunctionHandler__.html":
                page("Vec3 Entity.GetWorldPos()"),
            "C_ScriptBindSoul__DealDamage@IFunctionHandler__.html":
                page("soul:DealDamage(stamina, attackerId = invalid)"),
        })
        self.assertEqual(rows[("Game", "IsLoading")]["signature"],
                         "Game.IsLoading()")
        self.assertEqual(rows[("Entity", "GetWorldPos")]["signature"],
                         "Entity.GetWorldPos()")
        self.assertEqual(rows[("Soul", "DealDamage")]["signature"],
                         "soul:DealDamage(stamina, attackerId = invalid)")

    def test_syntax_naming_another_method_is_ignored(self):
        rows = self.load({
            "C_PlayerStateHandlerScriptBind__ChangeUnstanceJoined"
            "@IFunctionHandler__.html":
                page("ChangeUnstaceJoined(Wuid object, string stance)"),
        })
        self.assertEqual(
            rows[("PlayerStateHandler", "ChangeUnstanceJoined")]["signature"],
            "PlayerStateHandler.ChangeUnstanceJoined(...)")

    def test_duplicate_pages_keep_best_signature(self):
        rows = self.load({
            "CScriptBindAI__Signal@IFunctionHandler__.html": page(),
            "CScriptBind_AI__Signal@IFunctionHandler__.html":
                page("AI.Signal(signalFilter, signalType[, extra])"),
        })
        self.assertEqual(rows[("AI", "Signal")]["signature"],
                         "AI.Signal(signalFilter, signalType[, extra])")

    def test_checkout_root_descends_into_script_bind_dir(self):
        with tempfile.TemporaryDirectory() as tmp:
            sub = Path(tmp) / "script_bind_2025_01_14"
            sub.mkdir()
            (sub / "CScriptBindSystem__Log@IFunctionHandler__.html").write_text(
                page("System.Log(message)"), encoding="utf-8")
            rows = gen.load_script_bind(Path(tmp))
        self.assertEqual([r["name"] for r in rows], ["Log"])


class MergeTest(unittest.TestCase):
    def test_script_bind_params_keep_vanilla_colon_and_summary(self):
        rows = gen.merge_entries([
            gen.entry("Soul", "AddBuff", "soul:AddBuff(arg1)", "Manual.",
                      confirmed=True, uses=10, source="tsv"),
            gen.entry("Soul", "AddBuff", "Soul.AddBuff(buff_id[, perk_id])",
                      source="script_bind"),
        ])
        self.assertEqual(rows[0]["signature"],
                         "soul:AddBuff(buff_id[, perk_id])")
        self.assertEqual(rows[0]["summary"], "Manual.")
        self.assertTrue(rows[0]["confirmed"])
        self.assertEqual(rows[0]["uses"], 10)

    def test_documented_empty_params_lose_to_observed_optional(self):
        rows = gen.merge_entries([
            gen.entry("Entity", "GetWorldPos",
                      "entity:GetWorldPos([vecToPlayer])",
                      confirmed=True, uses=15, source="tsv"),
            gen.entry("Entity", "GetWorldPos", "Entity.GetWorldPos()",
                      source="script_bind"),
        ])
        self.assertEqual(rows[0]["signature"],
                         "entity:GetWorldPos([vecToPlayer])")

    def test_documented_empty_params_beat_ellipsis(self):
        rows = gen.merge_entries([
            gen.entry("System", "Quit", "System.Quit(...)",
                      confirmed=True, source="tsv"),
            gen.entry("System", "Quit", "System.Quit()",
                      source="script_bind"),
        ])
        self.assertEqual(rows[0]["signature"], "System.Quit()")


class LuaStateTest(unittest.TestCase):
    def load(self, text):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "LuaState.txt"
            path.write_text(text, encoding="utf-8")
            return gen.load_lua_state(path)

    def test_sorted_shape_top_level_only(self):
        pairs = self.load(
            " ACTIVATION_TIMER=0\n"
            " System = {\n\t LogAlways()\n\t Nested = {\n\t\t Deep()\n\t }\n }\n"
            " BareGlobal()\n")
        self.assertEqual(pairs, {("System", "LogAlways")})

    def test_numbered_shape(self):
        pairs = self.load(
            "[   104]  Dice = {\n[   157] \t SetAdvantage()\n[   526]  }\n")
        self.assertEqual(pairs, {("Dice", "SetAdvantage")})

    def test_apply_confirms_and_adds_known_globals_only(self):
        rows = gen.merge_entries([
            gen.entry("System", "LogAlways", "System.LogAlways(sText)",
                      source="script_bind"),
            gen.entry("Soul", "AddBuff", "soul:AddBuff(buff_id)",
                      source="script_bind"),
        ])
        rows = gen.apply_lua_state(rows, {
            ("System", "LogAlways"), ("System", "Quit"),
            ("System", "max_trace_level"), ("Soul", "OnUse"),
            ("UnknownTable", "Whatever"),
        })
        by_key = {(r["table"], r["name"]): r for r in rows}
        self.assertTrue(by_key[("System", "LogAlways")]["confirmed"])
        self.assertEqual(by_key[("System", "Quit")]["signature"],
                         "System.Quit(...)")
        self.assertNotIn(("System", "max_trace_level"), by_key)
        self.assertNotIn(("Soul", "OnUse"), by_key)
        self.assertNotIn(("UnknownTable", "Whatever"), by_key)


class TsvTest(unittest.TestCase):
    def test_vanilla_tsv_shape(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "api.tsv"
            path.write_text(
                "table\tfunction\tsignature\tsummary\tconfirmed\tuses\n"
                "System\tLogAlways\tSystem.LogAlways(message)\tLogs.\ty\t0\n"
                "?\tOrphan\tOrphan()\t\tn\t0\n",
                encoding="utf-8")
            rows = gen.load_tsv(path)
        self.assertEqual(len(rows), 1)
        self.assertTrue(rows[0]["confirmed"])


if __name__ == "__main__":
    unittest.main()

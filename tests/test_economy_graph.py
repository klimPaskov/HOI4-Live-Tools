"""hoi4_economy_graph: the save reader, the recorder and the tool, on synthetic saves (no save of a real game here)."""

import csv
import helpers
import needs
import os
import shutil
import tempfile
import time
import unittest
from unittest import mock

needs.require_cv2()

from hoi4_live.analytics import economy_chart as chart, saves_economy as eco  # noqa: E402
from hoi4_live.state.savefile import SaveFile  # noqa: E402
from hoi4_live.tools import dispatch, registry  # noqa: E402

SOME = {"GER": (30, 20, 5), "USA": (100, 10, 8), "ENG": (30, 12, 15), "ABC": (3, 2, 1)}


def save_text(date="1936.1.1.12", factories=None, game="game-1", player="GER", block="many", about="", extra=""):
    """A save with one state per country; ``block`` is how the game wrote it: one line or many."""
    def buildings(levels):
        out = "\t\tbuildings={\n\t\t\tinfrastructure={\n\t\t\t\tlevel=2\n\t\t\t\tlevel=8\n\t\t\t}\n"
        for name, level in zip(("industrial_complex", "arms_factory", "dockyard"), levels):
            if level:
                out += ("\t\t\t%s={ level=%d partial_health=0 }\n" if block == "one"
                        else "\t\t\t%s={\n\t\t\t\tlevel=%d\n\t\t\t\tlevel=9\n\t\t\t}\n") % (name, level)
        return out + "\t\t}\n"

    def line(kind, active):
        effs = " ".join(["50.00000"] * active + ["10.00000"] * 5)
        effs = "{ %s }" % effs if block == "one" else "{\n\t\t\t\t\t%s\n\t\t\t\t}" % effs
        return ("\t\t\t%s_lines={\n\t\t\t\tid={ id=1 type=56 }\n\t\t\t\tactive_factories=%d\n\t\t\t\trequested_factories=99\n"
                "\t\t\t\tfactory_efficiencies=%s\n\t\t\t}\n" % (kind, active, effs))

    factories = factories or SOME
    states = "".join('\t%d={\n%s\t\tname="a } brace"\n\t\towner="%s"\n\t}\n' % (i, buildings(v), t)
                     for i, (t, v) in enumerate(factories.items(), 1))
    countries = "".join("\t%s={\n%s\t\tpolitics={\n\t\t\truling_party=\"fascism\"\n\t\t}\n\t\tproduction={\n%s%s\t\t}\n\t}\n"
                        % (t, about if t.startswith("D") else "", line("military", v[1]), line("naval", v[2]))
                        for t, v in factories.items())
    return ('HOI4txt\nplayer="%s"\ndate="%s"\n%sgame_unique_id="%s"\nmods={\n\t"Example"\n}\nstates={\n%s}\n'
            'countries={\n%s\tREB={ }\n}\nfaction={\n\tx=1\n}\n' % (player, date, extra, game, states, countries))


def content(path):
    with open(path, "rb") as f:
        return f.read()


class Base(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.dir, True)
        self.session = helpers.make_session(self.dir)
        self.session.cfg.user_dir = os.path.join(self.dir, "OneDrive", "Dokumente ü", "Hearts of Iron IV")
        self.session.cfg.game_dir = os.path.join(self.dir, "game")
        self.saves = self.session.cfg.saves_dir
        os.makedirs(self.saves)
        self.write("game/common/defines/00_defines.lua", "NProduction = {\n\tPOWERED_FACTORY_SPEED_MIL = 4.5, -- x\n"
                                                         "\tPOWERED_FACTORY_SPEED_NAV = 2.5,\n}\n")
        self.write("game/localisation/english/c_l_english.yml", 'l_english:\n GER_fascism:0 "German Reich"\n GER:0 "Germany"\n'
                                                                ' ENG:0 "United Kingdom"\n')
        self.settings("no")
        self.clock = 1000000
        keep = mock.patch("hoi4_live.gamedata.loc.Localisation._save_disk")      # no name cache on this machine
        keep.start()
        self.addCleanup(keep.stop)

    def write(self, rel, text):
        path = os.path.join(self.dir, *rel.split("/"))
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text)
        return path

    def settings(self, binary, autosave="MONTHLY"):
        with open(self.session.cfg.settings_path, "w") as f:
            f.write('autosave="%s"\nautosave_tocloud=no\nsave_as_binary=%s\n' % (autosave, binary))

    def save(self, name="autosave", **kw):
        path = os.path.join(self.saves, name + ".hoi4")
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(save_text(**kw))
        self.clock += 60
        os.utime(path, (self.clock, self.clock))
        return path

    def autosave(self, **kw):
        """As the game does it: the two older autosaves are renamed, the third is overwritten."""
        names = [os.path.join(self.saves, n + ".hoi4") for n in ("autosave", "oldautosave", "olderautosave")]
        for newer, older in ((1, 2), (0, 1)):
            if os.path.exists(names[newer]):
                os.replace(names[newer], names[older])
        return self.save(**kw)

    def graph(self, **args):
        return dispatch.call(self.session, "hoi4_economy_graph", args)

    def drawn(self, **args):
        out = self.graph(**args)
        self.assertFalse(out["isError"], out["content"][0]["text"])
        return out["structuredContent"]

    def refused(self, **args):
        out = self.graph(**args)
        self.assertTrue(out["isError"])
        return out["content"][0]["text"], out["structuredContent"]


class Reader(Base):
    def test_both_ways_the_game_writes_a_block(self):
        want = {"civ": 30, "mil": 20, "dock": 5, "mil_used": 20, "dock_used": 5, "mil_eff": 10.0, "dock_eff": 2.5}
        for block in ("one", "many"):
            for newline in ("\n", "\r\n"):
                path = self.write("a.hoi4", save_text(block=block).replace("\n", newline))
                got = eco.parse_save(path)
                self.assertEqual(got["countries"]["GER"], want, (block, newline))
                self.assertEqual((sorted(got["countries"]), got["date"], got["player"], got["about"]["GER"]),
                                 (["ABC", "ENG", "GER", "USA"], "1936.1.1.12", "GER", {"ideology": "fascism"}))

    def test_the_cut_between_two_reads_can_be_anywhere(self):
        path = self.write("a.hoi4", save_text())
        want = eco.parse_save(path)["countries"]
        for size in (1, 7, 64, 333):
            with mock.patch.object(eco, "CHUNK", size):
                self.assertEqual(eco.parse_save(path)["countries"], want, size)

    def test_same_numbers_as_the_other_save_reader(self):
        path = self.write("a.hoi4", save_text(block="one"))
        got = eco.parse_save(path)["countries"]
        with SaveFile(path, use_cache=False) as sf:
            for key, state in sf.get("states/*").items():
                b = state["buildings"]
                self.assertEqual([got[state["owner"]].get(f, 0) for f in ("civ", "mil", "dock")],
                                 [b[n]["level"] for n in ("industrial_complex", "arms_factory", "dockyard")], key)

    def test_a_save_it_cannot_read_is_an_error_and_never_zeros(self):
        text = save_text()
        for content, code in ((b"HOI4bin\0\1", "binary"), (b"PK\3\4", "compressed"), (b"hello", "not_a_save"),
                              (text[:text.index("countries={") + 200].encode(), "truncated"),
                              (text.replace("\t", "    ").encode(), "unknown_layout"),
                              (text.replace("industrial_complex", "x").replace("arms_factory", "x").replace(
                                  "dockyard", "x").replace("_lines", "").encode(), "unknown_layout")):
            path = os.path.join(self.dir, "b.hoi4")
            with open(path, "wb") as f:
                f.write(content)
            with self.assertRaises(eco.SaveError) as cm:
                eco.parse_save(path)
            self.assertEqual(cm.exception.code, code)

    def test_a_mods_defines_change_the_estimate(self):
        game, mod = os.path.join(self.dir, "game"), os.path.join(self.dir, "mod")
        self.assertEqual(eco.factory_speeds(game), {"mil": 4.5, "dock": 2.5})
        self.write("mod/common/defines/my_defines.lua", "NDefines.NProduction.POWERED_FACTORY_SPEED_MIL = 9\n")
        speeds = eco.factory_speeds(game, [{"path": mod, "replace_path": []}])
        self.assertEqual(speeds, {"mil": 9.0, "dock": 2.5})
        self.assertEqual(eco.estimate({"mil_eff": 10, "dock_eff": 2}, speeds), 95.0)
        self.assertIsNone(eco.factory_speeds(os.path.join(self.dir, "nothing")))

    def test_the_game_can_rename_and_replace_a_save_that_is_being_read(self):
        path = self.save()
        with eco.open_shared(path) as f:
            f.read(10)
            os.replace(path, path + ".old")
            self.assertIn(b"GER", f.read())


class Recording(Base):
    def recorder(self):
        return eco.Recorder(self.session, eco.store_for(self.session), poll=0.02)

    def test_a_year_of_autosaves_although_the_game_keeps_three(self):
        rec = self.recorder()
        for m in range(1, 13):
            self.autosave(date="1936.%d.1.1" % m, factories=dict(SOME, GER=(30 + m, 20, 5)))
            self.assertEqual(rec.tick(), [])                    # seen once: the game may still be writing it
            self.assertEqual(len(rec.tick()), 1)
        self.assertEqual(rec.tick(), [])
        self.assertEqual(len(os.listdir(self.saves)), 3)
        data = self.drawn(countries=["GER"])
        self.assertEqual((data["dates"], data["months_missing"]),
                         ({"first": "1936-01-01", "last": "1936-12-01", "saves": 12}, []))
        self.assertEqual((data["countries"][0]["first"], data["countries"][0]["last"]), (56, 67))

    def test_the_thread_records_and_stops_when_a_campaign_begins(self):
        self.save(name="before")
        rec = self.recorder()
        rec.start()
        self.save()
        store, game = eco.store_for(self.session), eco.read_head(os.path.join(self.saves, "autosave.hoi4"))["game"]
        deadline = time.time() + 10
        while not store.history(game)[0] and time.time() < deadline:
            time.sleep(0.02)
        self.assertEqual([r["file"] for r in store.history(game)[0]], ["autosave.hoi4"])
        self.session.set_mode("campaign")
        rec.join(5)
        self.assertFalse(rec.is_alive())

    def test_only_a_test_session_records_and_the_server_starts_it(self):
        with mock.patch.dict(os.environ, {"HOI4_LIVE_ECONOMY": "0"}):
            self.assertIsNone(eco.start_recorder(self.session))
        for mode in ("play", "campaign"):
            self.session.mode = mode
            self.assertIsNone(eco.start_recorder(self.session))
        self.session.mode = "test"
        with mock.patch.object(eco, "Recorder", side_effect=OSError), self.assertLogs("hoi4_live.economy", "ERROR"):
            self.assertIsNone(eco.start_recorder(self.session))     # logged; the server starts without it
        from hoi4_live.protocol import server
        with mock.patch.object(eco, "start_recorder") as start, mock.patch.object(server, "StdioServer"), \
                mock.patch.object(server, "open", create=True), mock.patch.object(server.sys, "stdout"), \
                mock.patch.object(server.sys, "stdin"):
            server.run(self.session)
        start.assert_called_once_with(self.session)

    def test_saves_are_only_read(self):
        path = self.save()
        before = (os.stat(path).st_mtime_ns, content(path))
        rec = self.recorder()
        rec.done.clear()
        rec.tick(), rec.tick()
        self.drawn()
        self.assertEqual(before, (os.stat(path).st_mtime_ns, content(path)))
        self.assertEqual(os.listdir(self.saves), ["autosave.hoi4"])

    def test_an_older_save_loaded_later_leaves_the_history_after_it(self):
        store = eco.store_for(self.session)
        for m in (1, 2, 3, 4):
            store.ingest(self.save(date="1936.%d.1.1" % m))
        store.ingest(self.save(date="1936.3.1.1", factories=dict(SOME, GER=(1, 1, 1))))   # March again, after a reload
        data = self.drawn(countries=["GER"])
        self.assertEqual((data["dates"]["last"], data["countries"][0]["last"]), ("1936-03-01", 3))
        self.assertEqual(data["dates_left_out"]["dates"], ["1936.4.1.1"])

    def play(self, rec, *months, **kw):
        """Autosaves of these months of 1936, recorded while they come. GER has 100 + n factories in the n-th save."""
        for m in months:
            self.count = getattr(self, "count", 100) + 1
            self.autosave(date="1936.%d.1.1" % m, factories=dict(SOME, GER=(self.count, 0, 0)), **kw)
            rec.tick(), rec.tick()

    def german(self, **args):
        data = self.drawn(countries=["GER"], **args)
        with open(data["csv"], encoding="utf-8-sig", newline="") as f:
            return data, [(r["date"], int(r["factories"])) for r in csv.DictReader(f)]

    def test_an_older_save_loaded_in_the_middle_goes_on_from_that_save(self):
        rec = self.recorder()
        self.play(rec, 1, 2, 3, 4, 5)                                         # 101 to 105
        self.play(rec, 4, 5, 6)                                               # March was loaded: 106 to 108
        data, rows = self.german()
        self.assertEqual(rows, [("1936-01-01", 101), ("1936-02-01", 102), ("1936-03-01", 103), ("1936-04-01", 106),
                                ("1936-05-01", 107), ("1936-06-01", 108)])
        self.assertNotIn("dates_left_out", data)                              # each of those dates is in the graph
        self.play(rec, 3)                                                     # and February loaded after that
        data, rows = self.german()
        self.assertEqual(rows, [("1936-01-01", 101), ("1936-02-01", 102), ("1936-03-01", 109)])
        self.assertEqual(data["dates_left_out"]["dates"], ["1936.4.1.1", "1936.5.1.1", "1936.6.1.1"])

    def test_a_gap_after_a_reload_cannot_restore_discarded_months(self):
        rec = self.recorder()
        self.play(rec, 1, 2, 3, 4, 5, 6)
        self.play(rec, 3)                                      # new March replaces old March to June
        self.play(eco.Recorder(self.session, eco.store_for(self.session)), 6)
        data, rows = self.german()
        self.assertEqual([n for _, n in rows], [101, 102, 107, 108])
        self.assertEqual(data["months_missing"], ["1936.04", "1936.05"])
        self.assertEqual(data["dates_left_out"]["dates"], ["1936.4.1.1", "1936.5.1.1"])

    def test_an_autosave_after_reloading_can_match_the_original_counts(self):
        rec = self.recorder()
        self.play(rec, 1, 2, 3, 4)
        self.autosave(date="1936.2.1.1", factories=dict(SOME, GER=(102, 0, 0)))
        rec.tick(), rec.tick()
        self.assertEqual([n for _, n in self.german()[1]], [101, 102])

    def test_a_restart_of_the_game_or_the_server_goes_on_with_the_line(self):
        self.play(self.recorder(), 1, 2)
        self.play(eco.Recorder(self.session, eco.store_for(self.session)), 3, 6)      # off from March to June
        data, rows = self.german()
        self.assertEqual([n for _d, n in rows], [101, 102, 103, 104])
        self.assertEqual(data["months_missing"], ["1936.04", "1936.05"])

    def test_autosaves_from_before_the_server_started_are_kept_too(self):
        for m in (1, 2, 3):
            self.autosave(date="1936.%d.1.1" % m)
        rec = self.recorder()
        rec.tick(), rec.tick()
        self.play(rec, 4, 5, 6)                                               # the game has overwritten all three by now
        self.assertEqual(self.drawn()["dates"]["saves"], 6)

    def test_two_games_never_share_a_line(self):
        rec = self.recorder()
        self.play(rec, 1, 2, game="first")                                    # 101, 102
        self.play(rec, 1, 2, 3, game="second")                                # 103 to 105
        self.play(rec, 3, game="first")                                       # 106: the first one was loaded again
        data, rows = self.german()
        self.assertEqual([n for _d, n in rows], [101, 102, 106])
        self.assertEqual((data["other_games"]["count"], data["other_games"]["newest_saves"]),
                         (1, ["oldautosave.hoi4: GER, 1936.3.1.1"]))
        self.assertEqual([n for _d, n in self.german(save="oldautosave")[1]], [103, 104, 105])

    def test_equal_size_and_timestamp_do_not_merge_files(self):
        rec = self.recorder()
        a = self.save("a", date="1936.1.1.1")
        b = self.save("b", date="1936.2.1.1")
        os.utime(a, (self.clock, self.clock))
        self.assertEqual(os.path.getsize(a), os.path.getsize(b))
        self.assertEqual(os.stat(a).st_mtime_ns, os.stat(b).st_mtime_ns)
        rec.tick()
        self.assertEqual(len(rec.tick()), 2)
        self.assertEqual(self.drawn()["dates"]["saves"], 2)

    def test_multiplayer_autosave_never_enters_a_single_player_history(self):
        rec = self.recorder()
        one = self.save("single", date="1936.1.1.1")
        self.autosave(date="1936.2.1.1", extra='player_countries={\n\tGER={\n\t\tuser="a"\n\t}\n'
                                               '\tENG={\n\t\tuser="b"\n\t}\n}\n')
        rec.tick()
        self.assertEqual([r["file"] for r in rec.tick()], ["single.hoi4"])
        self.assertEqual(self.drawn(save=one)["dates"]["saves"], 1)
        self.assertEqual(self.refused(save="autosave")[1]["error"], "multiplayer")

    def test_a_save_that_names_no_game_is_joined_with_none(self):
        text = save_text(date="1936.%d.1.1")
        for m in (1, 2):
            path = os.path.join(self.saves, "s%d.hoi4" % m)
            with open(path, "w", encoding="utf-8") as f:
                f.write((text % m).replace('game_unique_id="game-1"\n', ""))
            os.utime(path, (self.clock + m, self.clock + m))
        data = self.drawn()
        self.assertEqual((data["dates"]["saves"], data["dates"]["last"]), (1, "1936-02-01"))
        self.assertIn("names no game", data["no_game_id"])

    def test_a_copy_of_an_older_save_is_not_a_reload(self):
        rec = self.recorder()
        self.play(rec, 1, 2, 3)
        self.clock += 60
        shutil.copyfile(os.path.join(self.saves, "olderautosave.hoi4"), os.path.join(self.saves, "keep.hoi4"))
        os.utime(os.path.join(self.saves, "keep.hoi4"), (self.clock, self.clock))
        self.assertEqual([n for _d, n in self.german()[1]], [101, 102, 103])
        other = os.path.join(self.dir, "elsewhere")
        shutil.copytree(self.saves, other)
        for name in ("autosave", "oldautosave", "olderautosave"):             # copies written in the wrong order
            self.clock += 60
            os.utime(os.path.join(other, name + ".hoi4"), (self.clock, self.clock))
        self.assertEqual([n for _d, n in self.german(save=other)[1]], [101, 102, 103])
        self.play(rec, 4)
        self.assertEqual([n for _d, n in self.german()[1]], [101, 102, 103, 104])

    def test_missing_months(self):
        self.assertEqual(eco.missing_months(["1936.11.1.1", "1937.2.5.3"]), ["1936.12", "1937.01"])
        self.assertEqual(eco.missing_months(["1936.11.1.1", "1936.12.30.1"]), [])


class Tool(Base):
    def test_one_save_gives_a_bar_per_country(self):
        self.save(block="one")
        out = self.graph()
        data = out["structuredContent"]
        self.assertEqual([c["tag"] for c in data["countries"]], ["USA", "ENG", "GER", "ABC"])
        self.assertEqual([c["last"] for c in data["countries"]], [118, 57, 55, 6])
        self.assertEqual([c["name"] for c in data["countries"]], ["USA", "United Kingdom", "German Reich", "ABC"])
        self.assertIn("bars", data["next"])
        self.assertIn("owned states", data["metric_is"])
        self.assertIn("trade", data["metric_is"].lower())
        self.assertEqual(out["content"][1]["mimeType"], "image/png")
        from PIL import Image
        with Image.open(data["picture"]) as img:
            self.assertEqual(img.size, (1920, 1080))
            self.assertIn((0x25, 0x7d, 0xe0), {c for _n, c in img.convert("RGB").getcolors(1 << 24)})

    def test_lines_csv_gaps_and_a_country_that_appears_later(self):
        some = {t: v for t, v in SOME.items()}
        self.save("a", date="1936.1.1.1", player="ABC")
        self.save("b", date="1936.2.1.1", player="ABC")
        self.save("c", date="1936.4.1.1", player="ABC", factories=dict(some, D01=(2, 2, 0)),
                  about='\t\toriginal_tag="GER"\n')
        data = self.drawn(names={"abc": "Example Republic"}, countries=["abc", "D01", "GER"])
        self.assertEqual(data["months_missing"], ["1936.03"])
        self.assertNotIn("autosave to monthly", data["why_missing"])
        self.settings("no", "HALF_YEAR")
        self.assertIn("autosave to monthly", self.drawn()["why_missing"])
        self.assertEqual([c["name"] for c in data["countries"]], ["Example Republic", "German Reich (D01)", "German Reich"])
        self.assertEqual((data["countries"][1]["first"], data["countries"][1]["last"]), (4, 4))
        with open(data["csv"], encoding="utf-8-sig", newline="") as f:
            rows = list(csv.DictReader(f))
        self.assertEqual([(r["date"], r["tag"], r["factories"]) for r in rows if r["tag"] == "D01"],
                         [("1936-01-01", "D01", "0"), ("1936-02-01", "D01", "0"), ("1936-04-01", "D01", "4")])
        # GER: 20 military factories at 50 % x 4.5 and 5 dockyards at 50 % x 2.5
        self.assertEqual(rows[2]["ic_estimate_uncalibrated"], "51.2")
        self.assertNotIn("ic", rows[2])

    def test_csv_treats_country_names_as_text_without_changing_the_legend(self):
        self.save()
        names = {"GER": "=1+2", "USA": "  +7", "ENG": "@example", "ABC": "Example, Republic"}
        data = self.drawn(names=names)
        self.assertEqual({c["tag"]: c["name"] for c in data["countries"]}, names)
        with open(data["csv"], encoding="utf-8-sig", newline="") as f:
            saved = {r["tag"]: r["country"] for r in csv.DictReader(f)}
        self.assertEqual(saved, {"GER": "'=1+2", "USA": "'  +7", "ENG": "'@example", "ABC": "Example, Republic"})

    def test_the_player_is_added_to_the_largest_six(self):
        many = {"A%02d" % i: (50 - i, 1, 1) for i in range(9)}
        self.save(factories=dict(many, ABC=(1, 0, 0)), player="ABC")
        self.assertEqual([c["tag"] for c in self.drawn()["countries"]], ["A00", "A01", "A02", "A03", "A04", "A05", "ABC"])

    def test_first_zero_is_data_and_a_new_country_starts_on_its_own_date(self):
        self.save("a", date="1936.1.1.1", factories={"GER": (20, 2, 0)})
        self.save("b", date="1936.2.1.1", factories={"GER": (20, 2, 0), "D01": (1, 0, 3)})
        with mock.patch.object(chart, "lines", wraps=chart.lines) as draw:
            data = self.drawn(metric="dockyards", countries=["GER"])
            self.assertEqual(data["countries"][0]["last"], 0)
            self.assertEqual([v for h, v in draw.call_args.args[0][0]["points"]], [0, 0])
            data = self.drawn(metric="dockyards", countries=["D01"])
            self.assertEqual(data["countries"][0]["first"], 3)
            self.assertEqual([v for h, v in draw.call_args.args[0][0]["points"]], [3])
            self.assertEqual(data["dates"]["first"], "1936-01-01")

    def test_each_call_keeps_its_own_picture_and_table(self):
        self.save()
        with mock.patch("hoi4_live.tools.economy_graph_tools.time.strftime", return_value="120000"):
            one = self.drawn(countries=["GER"])
            two = self.drawn(countries=["USA"])
        for key in ("picture", "csv"):
            self.assertNotEqual(one[key], two[key])
            self.assertNotEqual(content(one[key]), content(two[key]))

    def test_ic_says_estimate_in_the_answer_and_the_picture(self):
        self.save("a", date="1936.1.1.1")
        self.save("b", date="1936.2.1.1")
        with mock.patch.object(chart, "lines", wraps=chart.lines) as draw:
            out = self.graph(metric="ic")
        self.assertTrue(draw.call_args.args[4])
        self.assertIn("uncalibrated ESTIMATE", out["content"][0]["text"])
        self.assertIn("NOT calibrated", out["structuredContent"]["metric_is"])
        shutil.rmtree(os.path.join(self.dir, "game"))
        self.assertIn("defines", self.refused(metric="ic")[0])
        self.assertIn("empty", self.drawn()["csv_column_ic_estimate_uncalibrated"])

    def test_a_binary_save_says_what_to_set_and_nothing_is_edited(self):
        path = os.path.join(self.saves, "autosave.hoi4")
        with open(path, "wb") as f:
            f.write(b"HOI4bin\0\0")
        self.settings("yes", "YEARLY")
        before = content(self.session.cfg.settings_path)
        # the check for the console tools would call every binary save an Ironman game and hide what to set
        with mock.patch("hoi4_live.game.gamemode.check", side_effect=AssertionError):
            text, data = self.refused()
        self.assertIn("save_as_binary=no", text)
        self.assertIn("monthly", text)
        self.assertIn(self.session.cfg.settings_path, text)
        self.assertEqual(data["error"], "binary_save")
        self.assertEqual(content(self.session.cfg.settings_path), before)
        self.settings("no")
        self.assertIn("Ironman", self.refused()[0])

    def test_refused_outside_test_mode_and_in_multiplayer(self):
        self.save()
        self.save("mp", game="game-2", extra='player_countries={\n\tGER={\n\t\tuser="a"\n\t}\n\tENG={\n\t\tuser="b"\n\t}\n}\n')
        self.assertEqual(self.refused()[1]["error"], "multiplayer")
        self.assertEqual(self.drawn(save="autosave")["dates"]["saves"], 1)
        self.session.mode = "play"
        self.assertEqual(self.refused()[1]["error"], "test_mode_required")
        self.session.set_mode("campaign")
        self.assertEqual(self.refused()[1]["error"], "test_tool_not_in_campaign")
        self.assertTrue(registry.get("hoi4_economy_graph").test_only)

    def test_other_games_folders_and_mistakes(self):
        self.assertEqual(self.refused()[1]["error"], "no_save")
        self.save("old", game="game-0", date="1938.1.1.1")
        self.save("new")
        self.assertEqual(self.drawn()["dates"], {"first": "1936-01-01", "last": "1936-01-01", "saves": 1})
        self.assertEqual(self.drawn(save="old")["dates"]["last"], "1938-01-01")
        self.assertIn("ABC, ENG, GER, USA", self.refused(countries=["XYZ"])[0])
        self.assertIn("no save or folder", self.refused(save="nothing")[0])
        # copies in a folder: their file times say nothing, so no month is taken for a left history
        for name, month in (("autosave", 3), ("oldautosave", 2), ("olderautosave", 1)):
            path = self.write("copies/%s.hoi4" % name, save_text(date="1936.%d.1.1" % month, game="game-3"))
            self.clock += 60
            os.utime(path, (self.clock, self.clock))
        data = self.drawn(save=os.path.join(self.dir, "copies"))
        self.assertEqual((data["dates"]["saves"], data["months_missing"]), (3, []))


class Chart(unittest.TestCase):
    def test_a_country_keeps_its_color(self):
        every = chart.colors(["GER", "ENG", "SOV", "USA", "JAP", "ITA", "FRA", "ABC"])
        self.assertEqual(len(set(every.values())), 8)
        few = chart.colors(["ABC", "SOV", "GER"])
        self.assertEqual((few["GER"], few["SOV"]), (every["GER"], every["SOV"]))

    def test_axes(self):
        self.assertEqual(chart.value_ticks(182), [0, 50, 100, 150, 200])
        self.assertEqual(chart.value_ticks(0), [0, 1, 2, 3, 4])
        from hoi4_live.analytics import gamehour
        a, b, c = (gamehour.hour(d) for d in ("1936.1.1.12", "1937.12.1.1", "1936.1.20.1"))
        self.assertEqual([t for _h, t in chart.month_ticks(a, b)][:2], ["Jan 1936", "Apr 1936"])
        self.assertEqual([t for _h, t in chart.month_ticks(a, c)], ["1 Jan 1936", "20 Jan 1936"])

    def test_close_factory_counts_keep_their_own_color_at_the_last_save(self):
        from PIL import ImageColor
        counts = {"USA": 161, "JAP": 57, "ITA": 56, "FRA": 54}
        series = [{"tag": tag, "name": tag, "points": [(0, v), (744, v)]} for tag, v in counts.items()]
        image = chart.lines(series, "Factories", "")
        _, top, right, bottom = chart.PLOT
        scale = (bottom - top) / chart.value_ticks(max(counts.values()))[-1]
        for tag, value in counts.items():
            color = ImageColor.getrgb(chart.colors(counts)[tag])
            y = bottom - value * scale
            pixel = image.getpixel((right - 3, round(y)))
            self.assertLess(max(abs(a - b) for a, b in zip(color, pixel)), 60, tag)

    def test_labels_never_overlap(self):
        ys = chart._spread([300, 301, 302, 895, 896], 62, 220, 894)
        self.assertTrue(all(b - a >= 62 for a, b in zip(ys, ys[1:])))
        self.assertTrue(220 <= ys[0] and ys[-1] <= 894)


if __name__ == "__main__":
    unittest.main()

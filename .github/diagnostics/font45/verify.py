import json
import sys
from pathlib import Path


WEIGHTS = (400, 700)
DPIS = (96, 120, 144)
CASES = ("retina", "regular", "yahei")
HAN = set("制度")


def read_probe(path):
    faces = {}
    cases = {}
    active_case = None
    for line in path.read_text(encoding="utf-8").splitlines():
        fields = line.split("\t")
        match fields[0]:
            case "font":
                faces[fields[1]] = fields[2] == "1"
            case "case":
                active_case = (fields[1], int(fields[2]), int(fields[3]))
                cases[active_case] = []
            case "run":
                left, top, right, bottom = map(int, fields[8].split(","))
                ink_present = right > left and bottom > top
                for item in fields[9].strip(",").split(","):
                    scalar, glyph, advance = item.split(":")
                    cases[active_case].append(
                        (chr(int(scalar, 16)), int(glyph, 16), float(advance),
                         fields[3], fields[4], int(fields[5]), int(fields[6]), ink_present, fields[10])
                    )
    return faces, cases


def signature(runs):
    return [run for run in runs if run[0] in HAN]


def main(raw_path, result_path):
    faces, cases = read_probe(raw_path)
    required = ("Fira Code Retina", "Fira Code", "微软雅黑", "Microsoft YaHei")
    if not all(faces.get(name) for name in required):
        raise ValueError("Required system font family absent")
    if set(cases) != {(name, weight, dpi) for name in CASES for weight in WEIGHTS for dpi in DPIS}:
        raise ValueError("Missing or unexpected native render cases")
    rows = []
    for weight in WEIGHTS:
        for dpi in DPIS:
            baseline = signature(cases["yahei", weight, dpi])
            if len(baseline) != 4 or not all(
                glyph > 0 and advance > 0 and family == "Microsoft YaHei" and ink
                for _, glyph, advance, family, _, _, _, ink, _ in baseline
            ):
                raise ValueError(f"Microsoft YaHei control did not render all Han glyphs: {weight}, {dpi}")
            row = {"weight": weight, "dpi": dpi, "yahei": baseline}
            for scenario in ("retina", "regular"):
                runs = cases[scenario, weight, dpi]
                latin = [run for run in runs if run[0] in "AB012"]
                expected = "FiraCode-Retina" if scenario == "retina" else "FiraCode-" + ("Regular" if weight == 400 else "Bold")
                latin_faces = {run[-1] for run in latin}
                if len(latin) != 5 or any(run[1] <= 0 for run in latin) or latin_faces != {expected}:
                    raise ValueError(f"Unexpected source face {scenario}: {latin_faces}")
                han = signature(runs)
                row[scenario] = {"latinPostScriptName": expected, "han": han, "matchesYaHei": han == baseline}
            rows.append(row)
    matched = all(row[stack]["matchesYaHei"] for row in rows for stack in ("retina", "regular"))
    result = {"verdict": "matched-native-glyphs" if matched else "different-native-glyphs",
              "systemFamilies": faces, "comparisons": rows}
    result_path.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

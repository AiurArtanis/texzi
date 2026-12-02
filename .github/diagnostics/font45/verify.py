import json
import sys
from pathlib import Path


WEIGHTS = (400, 700)
DPIS = (96, 120, 144)
CASES = ("mixed", "yahei", "fira", "alias", "latin-cjk")
HAN = set("制制作限制复制")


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
                         fields[3], fields[4], int(fields[5]), int(fields[6]), ink_present)
                    )
    return faces, cases


def signature(runs):
    return [run for run in runs if run[0] in HAN]


def main(raw_path, result_path):
    faces, cases = read_probe(raw_path)
    if not all(faces.get(name) for name in ("Fira Code", "微软雅黑", "Microsoft YaHei")):
        raise ValueError("Required system font family absent")
    if set(cases) != {(name, weight, dpi) for name in CASES for weight in WEIGHTS for dpi in DPIS}:
        raise ValueError("Missing or unexpected native render cases")
    rows = []
    for weight in WEIGHTS:
        for dpi in DPIS:
            baseline = signature(cases["yahei", weight, dpi])
            mixed = cases["mixed", weight, dpi]
            alias = cases["alias", weight, dpi]
            if len(baseline) != 7 or not all(
                glyph > 0 and advance > 0 and family == "Microsoft YaHei" and ink
                for _, glyph, advance, family, _, _, _, ink in baseline
            ):
                raise ValueError(f"Microsoft YaHei control did not render all Han glyphs: {weight}, {dpi}")
            if signature(mixed) != baseline or signature(alias) != baseline:
                raise ValueError(f"Mixed fallback differs from control: {weight}, {dpi}")
            for runs in (mixed, alias):
                latin = [run for run in runs if run[0] in "A0123"]
                if len(latin) != 5 or any(run[3] != "Fira Code" or run[1] <= 0 for run in latin):
                    raise ValueError(f"Fira Code did not render all Latin characters: {weight}, {dpi}")
            rows.append({
                "weight": weight,
                "dpi": dpi,
                "han": [
                    {"char": char, "glyph": glyph, "advance": advance, "family": family,
                     "face": face, "weight": face_weight, "simulations": simulations}
                    for char, glyph, advance, family, face, face_weight, simulations, _ in baseline
                ],
                "firaOnlyHanFamilies": sorted({run[3] for run in signature(cases["fira", weight, dpi])}),
            })
    result = {"verdict": "matched-native-glyphs", "systemFamilies": faces, "comparisons": rows}
    result_path.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

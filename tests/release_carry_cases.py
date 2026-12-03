"""Release verifier witnesses for carrying Codex from an earlier release (expires with B1 story 003)."""
import hashlib
import json
import tarfile

from test_echo_install import require


def sha(data):
    return hashlib.sha256(data).hexdigest()


def refused(pack, call, diagnostic):
    try:
        call()
    except pack.BundleError as error:
        require(str(error) == diagnostic, f"diagnostic differs: {error}")
    else:
        raise AssertionError("refused input accepted: " + diagnostic)


def carry_cases(pack, release_box, assemble_fixture, default_pack, companion):
    """A release carries Codex bytes only from a verified earlier release with the pinned source."""
    carry = pack.package_carry
    with release_box(default_pack=default_pack, companion=companion) as box:
        work = box.root / "carry"
        work.mkdir()
        files = pack.archive_payload(box.archive)
        pin = json.loads(files["MANIFEST"])["components"]["codex"]["source_commit"]
        record, _ = carry.carried_codex(pack, box.assets, work / "from-dist", pin)
        require(record["form"] == "dist" and record["archive_sha256"] == sha(box.archive.read_bytes()), "dist carry record differs")
        require(record["files"] == {name: sha(files[name]) for name in carry.CARRIED}, "carried digests differ")
        require((work / "from-dist/codex-app-server").read_bytes() == files["bin/codex-app-server"], "carried bytes differ")
        bundle = work / "bundle"
        bundle.mkdir()
        with tarfile.open(box.archive) as source:
            source.extractall(bundle, filter="data")
        recovered, _ = carry.carried_codex(pack, bundle, work / "from-bundle", pin)
        require(recovered["form"] == "bundle" and recovered["files"] == record["files"], "bundle carry record differs")
        following = work / "following"
        following.mkdir()
        payload = box.root / "installer"
        assemble_fixture(following, box.files["bridge"], box.files["ca"], (payload, payload), default_pack, companion,
                         codex=work / "from-bundle", carried=recovered)
        archive = following / box.archive.name
        manifest = pack.verify(archive, following / "SHA256SUMS", require_companion=True)
        require(manifest["components"]["codex"]["carried_from"] == recovered, "carry provenance missing")
        require({name: manifest["files"][name] for name in carry.CARRIED} == record["files"], "carried release changed the assets")
        refused(pack, lambda: carry.carried_codex(pack, bundle, work / "other-pin", "c" * 40),
                "carried Codex source differs from the pinned release")
        (bundle / "bin/codex-app-server").write_bytes(b"rebuilt codex")
        refused(pack, lambda: carry.carried_codex(pack, bundle, work / "changed", pin), "manifest membership or digest mismatch")
        (bundle / "bin/codex-app-server").write_bytes(files["bin/codex-app-server"])
        (bundle / "licenses/unlisted.txt").write_bytes(b"unlisted")
        refused(pack, lambda: carry.carried_codex(pack, bundle, work / "extra", pin), "manifest membership or digest mismatch")
        (bundle / "licenses/unlisted.txt").unlink()
        (bundle / "bin/extra").write_bytes(b"unsafe name")
        refused(pack, lambda: carry.carried_codex(pack, bundle, work / "unsafe", pin), "unsafe bundle member")
        bare = work / "bare"
        bare.mkdir()
        (bare / "codex-app-server").write_bytes(files["bin/codex-app-server"])
        refused(pack, lambda: carry.carried_codex(pack, bare, work / "bare-out", pin), "carry source is neither a dist nor a release bundle")
        sums = box.assets / "SHA256SUMS"
        sums.write_text(sums.read_text().replace(sha(box.archive.read_bytes()), "0" * 64))
        refused(pack, lambda: carry.carried_codex(pack, box.assets, work / "bad-sums", pin), "asset checksum mismatch")
        forged = pack.archive_payload(archive)
        encoded = json.loads(forged["MANIFEST"])
        encoded["components"]["codex"]["carried_from"]["files"]["bin/codex-app-server"] = "0" * 64
        forged["MANIFEST"] = json.dumps(encoded).encode()
        refused(pack, lambda: pack.verify_payload(forged), "invalid carried Codex record")
    print("release-kit: codex carry dist=ACCEPTED bundle=ACCEPTED pin=REFUSED digest=REFUSED bare=REFUSED")

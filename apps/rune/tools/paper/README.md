# paper

Makes the sheet of paper the beta opens with (UI-50). It crumples a flat sheet of A-size paper in a physical simulation, traces the light on it, and writes the result as one compact file, played back by `src/paper_sheet.rs`:

```sh
CARGO_TARGET_DIR=/tmp/paper-target cargo run --release -- --out ../../assets/paper.bin
```

`--look DIR` also writes a few preview pictures (PPM). It takes some minutes on a normal machine and needs no GPU. The app never runs this: it only ships `assets/paper.bin`, so run it again and commit that file when the paper itself should change.

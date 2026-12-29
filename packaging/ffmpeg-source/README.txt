The complete source of the FFmpeg that Lith brings along on Windows.

It belongs to the build named in ffmpeg.env and was collected with collect.sh, by the builder's own
scripts and at the revisions they pin.

If you got it in parts, join them first: cat *-source.tar.* > source.tar

MANIFEST.tsv        every archive and the commands that fetched it
SHA256SUMS          checksums of all files here
build-scripts       BtbN/FFmpeg-Builds: configuration, patches and the steps that build everything
ffmpeg              FFmpeg itself
50-rav1e-crates     the Rust libraries that rav1e fetches while it is built
the others          one archive for each step in scripts.d

To build it again, unpack build-scripts, put the numbered archives into .cache/downloads there
(ffmpeg and the Rust libraries are fetched while building) and run
"./makeimage.sh win64 gpl-shared 9.1" and "./build.sh win64 gpl-shared 9.1". This needs Docker. The
compiler, GCC, is made by the scripts in images/ and is not part of the source here.

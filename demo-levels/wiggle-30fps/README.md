Blocks alternating 90°/270° (right/left) as 8ths at 140 BPM (214 ms apart).

The paddle turns at most `max(15, smallest paddle size)` degrees per frame, and
a block is judged on the first frame at or after its beat. A block 180° from the
last one needs `ceil((180 - 2w) / cap)` frames between judgements, where
`w = (size + 30) / 2` for a barely hit, `size / 2` for a clean one.

- Beats 4–11.5, 70° paddle: needs 2 frames. Fine at any frame rate.
- Beat 13: paddle shrinks to 20°, which also caps it at 20°/frame.
- Beats 16–31.5: needs 7 frames for a barely hit, 8 for a clean one. Every
  hit is impossible below ~32.7 FPS, clean hits below ~37.3 FPS.

For a human at 60 FPS (cranky/mouse): cross the cursor over the player within
~100 ms after each note.

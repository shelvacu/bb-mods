Like `../wiggle-30fps`, but 16ths at 105 BPM (143 ms apart), the paddle
shrinks to 16.5° at beat 1, and there's no normal-paddle section. The cap is
then 16.5°/frame, and each flip needs 9 frames for a barely hit, 10 for a clean
one: no hits below ~63 FPS, no clean hits below ~70 FPS.

16.5° is the largest paddle that still needs 9 frames, and 9 is the most any
size above the 15°/frame cap floor needs.

The click track plays every 16th until the notes end, in the ear of that
16th's note (right for 90°, left for 270°), accented on the beat.

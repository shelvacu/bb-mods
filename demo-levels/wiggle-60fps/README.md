Like `../wiggle-30fps`, but 16ths at 105 BPM (143 ms apart), and the paddle
shrinks to 16.5° at beat 10. The cap is then 16.5°/frame, and each flip needs 9
frames for a barely hit, 10 for a clean one: no hits below ~63 FPS, no clean
hits below ~70 FPS.

16.5° is the largest paddle that still needs 9 frames, and 9 is the most any
size above the 15°/frame cap floor needs.

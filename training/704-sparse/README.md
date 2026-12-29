# Save memory with sparse matrices

Store only the numbers that aren't zero, and solve large grids.

[Watch the video](https://matrust.dev/course/704-sparse/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A grid on the mounting plate**

   The motor heats the plate it's screwed to. How warm does that get? To find out, we lay a grid of 30 by 30 points on the plate. Each point passes heat to its four neighbours only.

2. **spy shows where the numbers are**

   That gives a matrix with 900 rows. spy draws a dot for every number that isn't zero. All we get is a few thin diagonals, the rest is empty.

3. **Compare the memory**

   full writes out all the zeros too, so we can compare the two. It's six and a half megabytes against 77 kilobytes. Sparse keeps the numbers and their places, nothing else.

4. **Solve it with the backslash**

   Our motor gives off 20 watts, and it covers this part of the plate. The backslash works as always, because it takes a sparse matrix too. The next line makes a picture of the answer.

5. **The temperature of the plate**

   Under the motor the plate is almost 10 degrees warmer than the hall. Towards the edge it stays cool.

6. **A much finer grid**

   Now I want 100 by 100 points. That's one number in the script, and F5. The picture gets smoother, and the hottest place is still about 10 degrees above the hall.

7. **What it costs**

   And what does that take in memory? The matrix has 10,000 rows now. Written out in full, it would take 800 megabytes. Sparse, it's less than one. So build a large grid sparse from the start.

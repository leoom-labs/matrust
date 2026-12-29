# Write a loop, then do without it

Add up readings one by one, then let one function do it.

[Watch the video](https://matrust.dev/course/402-loops/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The log has the speed, but not the distance**

   The long drive took two hours. Its log holds the speed every ten seconds, 720 readings. It doesn't say how far the rover went, but we can work that out.

2. **Start with an empty total**

   Each reading is good for ten seconds, so speed times ten gives a few metres. We add them up in a variable called total. It starts at zero, or it would keep growing with every run.

3. **A loop adds one piece at a time**

   "for" counts k from 1 to the number of readings. The line inside runs once for every k, and adds one piece. "end" closes the loop, and the last line turns metres into kilometres.

4. **F5: about 4.5 kilometres**

   F5 runs the script. There's the answer in kilometres, a bit less than four and a half.

5. **cumsum does it in one line**

   Adding up is so common that there's a function for it. cumsum takes the whole column at once, without a loop. The last value should be our total.

6. **Two ways, the same distance**

   Run it again. Both numbers agree. That's a check I like to make before I throw the loop away.

7. **Remove the loop, plot the distance**

   So the loop can go. cumsum has a bonus: it keeps every step on the way, so we can plot it.

8. **The distance, minute by minute**

   Now we see where the rover was at any minute. The small flat steps are moments when it stood still. After two hours it has reached 4.46 kilometres.

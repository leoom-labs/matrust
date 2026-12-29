# Stop only when it matters

Give a breakpoint a condition, and stop where an error happens.

[Watch the video](https://matrust.dev/course/504-stop-on-condition/) (1:07)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What happens on the way down?**

   On the way down, the motor feeds the battery, and the current is negative. Does our function count that correctly? This loop runs 719 times, and I don't want to stop at each one.

2. **A breakpoint with a condition**

   Click next to line 16, then right-click the dot and choose "Set/Modify Condition". Stop when the power is below zero.

3. **It stops where it matters**

   Call the function as before, with the whole log. It ran through all the others and waits at number 661, the first one below zero.

4. **Check the value**

   One step further, and this piece is negative too. So energy flows back into the battery, and that's right.

5. **Stop where an error happens**

   Errors can stop the code too. Quit, clear the breakpoint and type "dbstop if error". Now I leave out the last readings of the current.

6. **The values are still there**

   It waits at the line with the error, and we can still look around. 720 voltages, but only 700 currents. That's why it failed. "dbclear all" turns this off again, and "Quit Debugging" ends the run.

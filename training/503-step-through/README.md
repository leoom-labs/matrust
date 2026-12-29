# Step through a function

Follow the code line by line and find a wrong unit.

[Watch the video](https://matrust.dev/course/503-step-through/) (1:06)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The energy is 60 times too small**

   range_left gets its energy from energy_used in line 6, and that number is 60 times too small. So put a breakpoint there and call the function. It stops in line 6.

2. **Step into the function**

   "Step" would run the whole line at once. "Step In" follows the call, and now we're in energy_used.

3. **Who called this function?**

   The stack lists where we are: energy_used, called by range_left. Click on range_left to see its variables, and then come back.

4. **One line at a time**

   Three steps, and the first piece is there. It's 5.5. But 5.5 of what? The number alone doesn't say. The line says power times minutes, so these are watt-minutes.

5. **The wrong unit**

   And here they're divided by 3600. That turns watt-seconds into watt-hours. For minutes, it has to be 60.

6. **13 km are left**

   Quit, take the breakpoint away and correct the number. Save it. Now the function says 13.2 km. That fits a battery that's still three quarters full.

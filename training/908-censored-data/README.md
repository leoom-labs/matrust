# Use tests that ended too early

Count the motors that were still running when the test stopped.

[Watch the video](https://matrust.dev/course/908-censored-data/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The new motor outlived the test**

   The rover may get a better motor. Its life test stopped at 2400 hours, and by then 21 of the 60 motors were still running.

2. **A stop is not a failure**

   Here every motor counts as failed at its last hour. That's why the blue line falls to zero at 2400.

3. **The fit is too low**

   At 2400 hours the fit says 17 percent: that many motors live longer. But 21 of 60 did, and that's 35 percent.

4. **Mark the motors that still ran**

   The answer is called censoring. We pick stillRunning, a list with a 1 for each of these motors. It says: this one lived at least this long.

5. **Now the fit agrees with the test**

   The line now ends at 36 percent, close to what we counted.

6. **Read the scale and the shape**

   The scale is 2378 hours. By then 63 percent of the motors have failed. The shape is about 3.1, well above one, so they wear out.

7. **Keep both numbers**

   Export puts the fit into the Workspace, under the name pd1, with both numbers inside. Save its scale and shape with the project. And when you run a test yourself, write down for every part if it failed or was still running.

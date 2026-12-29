# See who calls the slow function

Read self time, total time and callers, and save a report.

[Watch the video](https://matrust.dev/course/506-profile-calls/) (0:56)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A map with thousands of calls**

   This function calculates how far the rover gets, for many speeds and loads. For each pair, it calls joule_per_metre. So where does the time go?

2. **Run it in the Profiler**

   Type the call, with 200 speeds, and run it.

3. **Total time and self time**

   The total time of range_map includes everything it calls. The self time is only its own lines. What's missing went into the functions below.

4. **Who calls it?**

   Click on joule_per_metre. Under Parents, you see who called it and how often: 4200 times. Each call is short, it's the number that counts.

5. **Follow the way up**

   Click the parent to go there. This is the line with the call, in the inner loop, and it takes most of the time. One call for a whole column of loads would be faster.

6. **Keep the measurement**

   Type a folder name and save the HTML report. It opens in any browser, so you can compare it with your next version.

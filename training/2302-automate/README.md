# Let the report run at night

Put the commands into a shell script that survives a broken log.

[Watch the video](https://matrust.dev/course/2302-automate/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One line a day is still work**

   Typing one line every evening goes well until you're on holiday. The rover has five logs from this week, and nobody should have to wait for them.

2. **Read all logs**

   -batch runs the script read_all and never waits for a key. Wednesday's log has lost the line with its names, so the script skips it. Thursday and Friday still get their numbers.

3. **Ask if it went well**

   Every command leaves a number behind, the exit status. Zero means that everything went well.

4. **This is what a failure looks like**

   Here I read Wednesday's log directly, and that ends with an error. Now the status is 1. A shell script can react to that.

5. **Nothing may run forever**

   A mistake in a loop could keep the computer busy all night. With --max-steps it ends after a fixed number of steps, and that counts as a failure too.

6. **Write the night script**

   A shell script is a file with terminal commands. The first one writes the report, the second one reads all logs and adds their numbers. Two bars mean: only if that fails, note it down.

7. **Try it by day**

   We start it by hand once, and the status is zero. The file holds the report and one line for each log. Wednesday is marked as skipped, so somebody can repair it.

8. **Let the clock start it**

   The scheduler of your computer can start this file every night. Look into the result once a week, because a script that says nothing isn't always healthy.

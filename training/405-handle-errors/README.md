# Handle an error in your script

Let a script skip a broken file and tell you about it.

[Watch the video](https://matrust.dev/course/405-handle-errors/) (1:11)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Five logs, one short script**

   The rover wrote one log a day, from Monday to Friday. This script opens them one after the other and prints the mean speed. Let's run it.

2. **It stops at Wednesday**

   Monday and Tuesday are fine, and then the script stops with an error. Wednesday's file has lost the line with the column names, so nothing in it is called speed. Thursday and Friday never got their turn.

3. **try: this may go wrong**

   One bad file shouldn't stop the others. We put "try" in front of the two lines that can fail.

4. **catch: what to do then**

   "catch" comes after them. When something fails, the script jumps here. The error lands in a variable, I call it problem. We print the file name and the message, and then the loop goes on.

5. **Four results and one clear note**

   Run it again. Wednesday is skipped, and we're told why. Thursday and Friday are back.

6. **Message for people, identifier for code**

   The error is still in the Workspace. Its message is a sentence for you and me. The identifier is a fixed name, so your code can tell a missing column from a missing file.

7. **Don't leave catch empty**

   Whatever you do in catch, print something. A silent one hides the day you've lost.

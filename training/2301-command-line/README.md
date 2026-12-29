# Run a script from a terminal

Get the numbers of a drive with one line and without a window.

[Watch the video](https://matrust.dev/course/2301-command-line/) (1:12)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The numbers, every morning**

   The rover drives every day, and every morning somebody wants the numbers. This is a terminal, a window for typed commands. A script runs from here as well.

2. **The script for the report**

   The report is a short script, and cat shows its lines. It cleans the recording of the drive and prints distance and energy. At the end it draws the curves.

3. **One line is enough**

   The name of the program, then the name of the script. Two hours, 4.46 kilometres and 60.7 watt-hours. The terminal is ready for the next line, and no window has opened.

4. **Keep the picture**

   But without a window, where are the curves? A word with two dashes is called an option, and --svg writes them into a file. There it is, ready for a report or a web page.

5. **Ask one question**

   For a single question you don't need a file. --eval runs the text between the quotes: the top speed of this drive was 1.01 metres per second.

6. **Look up the options**

   --help lists the options, and head stops after the first ten lines. One option, -batch, is made for scripts that run while nobody is there.

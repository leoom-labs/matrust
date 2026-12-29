# Pull numbers out of text

Turn text messages into numbers you can calculate with.

[Watch the video](https://matrust.dev/course/207-text/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Twelve radio messages, all text**

   The rover reports by radio while it drives, and all its messages end up in one text file. readlines makes a list with one message in every row. The battery voltage is in there twelve times, but always between words.

2. **split cuts a message at the spaces**

   Take the first message and split it at the spaces. The third piece is the voltage.

3. **It looks like a number, but it's text**

   Add 1 to that piece, and the 1 is glued to the end. The piece is still text. str2double turns it into a number, and now the sum is right.

4. **regexp finds a number by its neighbour**

   Counting pieces goes wrong as soon as a message has one more word. So look for a pattern instead: the word "battery", then digits and a dot. The round brackets say which part we want back.

5. **All twelve voltages in one go**

   Square brackets make one list of them, and str2double takes it in one go. The battery starts at 25.6 volts and ends at 25.2.

6. **The same steps in a script**

   The script read_messages.m has the same steps, and a second pattern for the motor temperature. At the end, sprintf puts both numbers into a sentence. Each percent sign is a place for one number.

7. **The news in one line**

   Now run it by its name. Twelve messages have become one line: 25.2 volts, and a motor at 41 degrees.

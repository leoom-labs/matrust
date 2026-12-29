# Run a model from a script

Seven loads, seven runs, one picture, and a model from commands.

[Watch the video](https://matrust.dev/course/2108-model-script/) (1:10)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What does a load cost?**

   The more our rover carries, the longer the start takes. How much longer? By hand I'd change the load, run and write down the time, seven times in a row.

2. **Three commands for one run**

   In a script, that's three commands. The first one reads the model without opening its window. set param changes a value, like the dialog does, and sim runs the model.

3. **Seven runs in a loop**

   The loop goes from no load to thirty kilograms. After every run, it looks for the first moment above 0.8 metres per second.

4. **The answer in one picture**

   I press Run, and the loop goes through all seven loads. Without a load, the start takes a quarter of a second, and with thirty kilograms 0.4.

5. **A model without a mouse**

   Commands can build a model too. new system makes an empty one, add block puts blocks from the library into it, with a place for each, and add line connects them.

6. **Have a look**

   open system shows the result. For three blocks the mouse is faster, but a script builds the hundredth model like the first.

7. **What the script keeps**

   The script stays in the project. Whoever reads it later sees which loads were tested, and can repeat it.

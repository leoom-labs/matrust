# Fill the gaps in your data

Find missing values, choose a rule for each sensor and fill them.

[Watch the video](https://matrust.dev/course/304-clean-gaps/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two sensors dropped out**

   Two sensors went silent on the long drive, one for 24 seconds, the other for 50. Nobody sees that in two hours of data, so I cut out eleven minutes around the gaps.

2. **Let the Data Cleaner count**

   Open the Data Cleaner from the list on the Apps page. It counts what is missing in every column: 12 values of the speed and 25 of the temperature.

3. **Look at the gap first**

   Go to the plot and choose the speed. Here's the hole. The rover kept driving meanwhile, so filling it with zeros would be wrong.

4. **Fill the speed with a straight line**

   Tick only the speed, then add the step "Clean missing data". Linear interpolation draws a line from the last good value to the next one. The orange part is what it filled in.

5. **The temperature gets its own rule**

   A second step takes care of the temperature, and only of that. A motor warms up slowly, so here we keep the last good value. That's "Previous value". It makes up no new numbers.

6. **The same steps for the whole drive**

   37 cells have changed, 12 and 25, as expected. Now switch to the whole log under Data. The steps stay. It had 135 empty cells, and the Summary shows none are left.

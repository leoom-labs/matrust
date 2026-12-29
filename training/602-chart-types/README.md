# Choose the right chart

Use dots, bars or a histogram, depending on your question.

[Watch the video](https://matrust.dev/course/602-chart-types/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A line is the wrong chart here**

   Does the rover need more current when it drives faster? Here's the current over the speed, drawn as a line, and it's a scribble. A line joins the readings in the order they came, and that order means nothing here.

2. **scatter draws one dot per reading**

   So we take scatter, which draws one dot for each reading. The slope of the ground goes in as the colour, and colorbar puts a scale beside it. Green is level ground, and yellow goes steeply up.

3. **Read the cloud of dots**

   Now it's clear: the faster it drives, the more current it takes. The yellow dots up here aren't mistakes, that's a steep hill. Down here the rover rolls downhill, and the motors charge the battery.

4. **Work out one number per ground**

   What does a metre cost on each kind of ground? From the trip log, groupsummary gives us the mean power and speed for each one. Power divided by speed is the energy for a metre.

5. **Names on the axis call for bars**

   There's nothing between concrete and grass, so we take bars, not a line. Concrete costs about 40 joules a metre, and grass almost 60.

6. **A histogram shows how often**

   And how fast does it usually drive? A histogram sorts the readings into slots, here 0.05 wide, and counts how many land in each one.

7. **Look for groups**

   The tallest bar stands at zero, and that's every stop. While it drives, it's mostly between 0.6 and 0.95. The average, 0.62, would've hidden these two groups.

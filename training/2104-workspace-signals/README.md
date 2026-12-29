# Feed in your own data

A real drive as the input, and the model against the measurement.

[Watch the video](https://matrust.dev/course/2104-workspace-signals/) (1:30)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Would the model have driven the same?**

   Our model has only driven on paper so far. But there's the recording of a real drive, two hours long. I give the model the same voltage and compare the speeds.

2. **The motor alone**

   The motor gets a small model of its own, drive check, without a controller. Its voltage is already known.

3. **From the Workspace into the model**

   The block From Workspace takes a variable and plays it into the model, line by line. It needs two columns, time and value, so I type both names in square brackets. That makes one table.

4. **From the model to the Workspace**

   The block To Workspace goes the other way, and collects the speed of the model. I call it model speed, and with ten seconds as the sample time it matches the recording row by row.

5. **Drive for two hours**

   The stop time is the end of the recording, and then I run it. The result lies in the variable out.

6. **Put both into one picture**

   First I draw the measured speed, then the model on top of it, and a legend that says which is which. And then I look closer at the last part of the drive.

7. **How well does it fit?**

   On the flat floor, the model is on average 0.18 metres per second too fast, almost a quarter. On the hill it's 0.4, because it knows neither friction nor slopes.

8. **What it's good for**

   It shows how the motor answers to a new voltage, so it's fine for trying out a controller. For the time of a long climb, I wouldn't trust it.

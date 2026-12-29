# Escape a local minimum

Two start points give two answers, so search the whole hall.

[Watch the video](https://matrust.dev/course/805-global-minimum/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Where should the radio mast stand?**

   Our radio mast can stand anywhere in the hall. The function mast gives the loss for each place. At 5 and 5 metres it's 51.5 decibels, and less would be better.

2. **Use the function file**

   We open the app Optimize. This time the rule is a file, so we choose Function file, and type its name.

3. **The first start point**

   We start near one corner, at 5 and 5 metres, and press Run. The solver finds 48 decibels, near 9 and 6 metres. Is that the best place in the hall?

4. **Another start, another answer**

   Let me try it from the other side. I start at 35 and 10 metres, and run it again. Now we get 44 decibels. So the first answer was only the nearest valley.

5. **Search the whole hall**

   Global minimum looks in every corner, so no hill can stop it. It needs the borders of the hall. They begin at zero and end at 40 and 20 metres.

6. **One map, two valleys**

   We run it and open the map, which now shows the whole hall. Here's the first valley, and here's the deeper one, where the search ended.

7. **The best place, and its price**

   The mast belongs at 29 and 13 metres. But the search took 820 tries, and the simple one only 21. Use it when you can't trust your start point.

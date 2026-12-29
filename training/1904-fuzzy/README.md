# Describe a quantity with words

Turn a distance into near, middle and far for a fuzzy controller.

[Watch the video](https://matrust.dev/course/1904-fuzzy/) (1:30)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **A careful driver thinks in words**

   In front of a wall, nobody takes out a stopwatch. You think: it's near, so brake. The rover can do that too, if it knows what near means.

2. **Start with the distance**

   An input is something we measure, like the distance to the wall. We give it a name and a range from 0 to 3 metres. That's all it needs, and Apply keeps it.

3. **Draw the word near**

   A word is drawn as a triangle, called a membership function. Its three numbers are the corners: near is fully true at the wall and ends at 2 metres. Add MF puts it into the picture, as a line that falls.

4. **Two more words**

   Middle has its top at one and a half metres and overlaps both of its neighbours, so no distance is left out. Far only begins at 1 metre and grows up to 3.

5. **Read how true a word is**

   The height is called membership, from 0 for not at all to 1 for fully. At 1 metre, near and middle are both half true. So the brake won't jump.

6. **Words for speed and brake**

   The speed gets two words as well, slow and fast. The brake is an output, something we decide. It goes from 0 to 100 percent, in three words.

7. **Save the words**

   Save .fis writes everything into one file, and I call it careful, because that's how the rover should drive.

8. **Look into the file**

   The command type shows what is inside. It's plain text, every word with its corners. Only the rules are still missing.
